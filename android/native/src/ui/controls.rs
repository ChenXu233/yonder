//! Shared controls: the fields, buttons, cards and badges every page uses.
//! The desktop's `src/ui/controls.rs` sets the appearance; this file is the
//! Android counterpart with touch-sized metrics.

use crate::ui::theme::pal;
use egui::{Align, Color32, FontId, Rect, RichText, Sense, Stroke, StrokeKind, Vec2, vec2};

use super::icons::{Icon, paint_icon};
use super::theme::{self, CONTROL_HEIGHT, CONTROL_RADIUS, PANEL_RADIUS, SMALL, TINY};
use crate::native_fields::{self, NativeFieldKind, NativeFieldSpec};

/// Pure `std + egui` slot for a native Android `FieldOverlay` EditText.
/// Draws only the field frame (plus hint when native overlay is inactive) and
/// registers the descriptor for `OverlayBridge`; text/caret belong to Java.
#[allow(clippy::too_many_arguments)]
pub fn native_field_slot(
    ui: &mut egui::Ui,
    key: &str,
    egui_id: egui::Id,
    size: Vec2,
    kind: NativeFieldKind,
    hint: &str,
    content_desc: &str,
    value: &mut String,
    password_mode: bool,
    show_password: bool,
    enabled: bool,
    is_last: bool,
    secure_compat: bool,
) -> egui::Response {
    let mut spec = NativeFieldSpec::new(key, egui_id, kind, hint, content_desc);
    spec.is_last = is_last;
    spec.password_mode = password_mode || kind == NativeFieldKind::Password;
    spec.show_password = show_password;
    spec.enabled = enabled;
    spec.secure_compat = secure_compat;
    spec.focused = native_fields::is_native_focused(ui.ctx(), key);
    let mut response = native_fields::register_field(ui, size, spec);
    let mut changed = false;
    if let Some(text) = native_fields::take_simulated_text(ui.ctx(), key) {
        if *value != text {
            *value = text;
            changed = true;
        }
    }
    if changed {
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, enabled, hint));
    response
}

/// Retained for non-Android / legacy call sites; local pages use `native_field_slot`.
#[allow(dead_code)]
pub fn field<'a>(value: &'a mut String, hint: &'a str) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(value)
        .font(FontId::proportional(theme::BODY))
        .background_color(pal().sidebar)
        .text_color(pal().text)
        .hint_text(RichText::new(hint).color(pal().muted))
        .vertical_align(Align::Center)
        .margin(theme::INPUT_MARGIN)
}

#[allow(dead_code)]
pub fn password_field<'a>(
    value: &'a mut String,
    hint: &'a str,
    reveal: bool,
) -> egui::TextEdit<'a> {
    field(value, hint).password(!reveal)
}

/// What the password field/eye row reported this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PasswordRowOutput {
    pub submitted: bool,
    pub changed: bool,
}

#[allow(dead_code)]
pub fn password_row(
    ui: &mut egui::Ui,
    value: &mut String,
    hint: &str,
    reveal: &mut bool,
    width: f32,
) -> bool {
    password_row_sized(
        ui,
        value,
        hint,
        reveal,
        width,
        CONTROL_HEIGHT,
        egui::Id::NULL,
        false,
        false,
    )
    .submitted
}

/// Password row backed by a native `FieldOverlay` EditText slot plus the egui
/// eye button in its own 48x48pt square to the right (never covered by the
/// native rect). Local masking stays on even in secure-keyboard compat mode.
#[allow(clippy::too_many_arguments)]
pub fn password_row_sized(
    ui: &mut egui::Ui,
    value: &mut String,
    hint: &str,
    reveal: &mut bool,
    width: f32,
    height: f32,
    id: egui::Id,
    lang_en: bool,
    secure_compat: bool,
) -> PasswordRowOutput {
    let mut out = PasswordRowOutput::default();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let field_width = (width - height - ui.spacing().item_spacing.x).max(48.0);
        let egui_id = if id == egui::Id::NULL {
            ui.make_persistent_id("controls-password-slot")
        } else {
            id
        };
        let response = native_field_slot(
            ui,
            native_fields::KEY_LOGIN_PASSWORD,
            egui_id,
            vec2(field_width, height),
            NativeFieldKind::Password,
            hint,
            hint,
            value,
            true,
            *reveal,
            true,
            true,
            secure_compat,
        );
        out.changed = response.changed();
        let (rect, toggle) = ui.allocate_exact_size(vec2(height, height), Sense::click());
        let eye_label = match (*reveal, lang_en) {
            (true, false) => "隐藏密码",
            (false, false) => "显示密码",
            (true, true) => "Hide password",
            (false, true) => "Show password",
        };
        toggle.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), eye_label)
        });
        if ui.is_rect_visible(rect) {
            let fill = if toggle.is_pointer_button_down_on() {
                pal().active
            } else if toggle.hovered() {
                pal().hover
            } else {
                pal().surface
            };
            ui.painter().rect_filled(rect, CONTROL_RADIUS, fill);
            ui.painter().rect_stroke(
                rect,
                CONTROL_RADIUS,
                Stroke::new(1.0, pal().line),
                egui::StrokeKind::Inside,
            );
            paint_icon(
                ui.painter(),
                Rect::from_center_size(rect.center(), vec2(22.0, 22.0)),
                if *reveal { Icon::EyeOff } else { Icon::Eye },
                if toggle.hovered() {
                    pal().text
                } else {
                    pal().muted
                },
            );
        }
        if toggle.clicked() {
            *reveal = !*reveal;
            native_fields::request_focus(ui.ctx(), native_fields::KEY_LOGIN_PASSWORD);
        }
    });
    out
}

/// The primary action: the accent fill with white text, filling the row.
/// While `busy` it shows a real time-animated `egui::Spinner` plus `label`
/// (stage text) at fixed >=48dp height and does not react; otherwise `enabled`
/// decides whether it can be pressed.
pub fn submit_row(ui: &mut egui::Ui, label: &str, busy: bool, enabled: bool) -> egui::Response {
    let width = ui.available_width();
    let height = CONTROL_HEIGHT.max(48.0);
    if busy {
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        ui.painter()
            .rect_filled(rect, CONTROL_RADIUS, pal().primary_fill);
        if ui.is_rect_visible(rect) {
            let galley = ui.painter().layout(
                label.to_owned(),
                FontId::proportional(theme::BODY),
                pal().primary_button_text(),
                (width - 56.0).max(40.0),
            );
            let gap = 8.0;
            let spinner_side = 20.0;
            let content_w = (spinner_side + gap + galley.size().x).min(width - 8.0);
            let left = rect.center().x - content_w / 2.0;
            let spinner_rect = Rect::from_center_size(
                egui::pos2(left + spinner_side / 2.0, rect.center().y),
                vec2(spinner_side, spinner_side),
            );
            egui::Spinner::new()
                .size(spinner_side)
                .color(pal().primary_button_text())
                .paint_at(ui, spinner_rect);
            ui.painter().galley(
                egui::pos2(
                    spinner_rect.right() + gap,
                    rect.center().y - galley.size().y / 2.0,
                ),
                galley,
                pal().primary_button_text(),
            );
        }
        return response;
    }
    ui.add_enabled_ui(enabled, |ui| {
        ui.add_sized(
            [width, height],
            egui::Button::new((
                egui::Atom::grow(),
                RichText::new(label)
                    .color(pal().primary_button_text())
                    .strong(),
                egui::Atom::grow(),
            ))
            .gap(0.0)
            .fill(pal().primary_fill)
            .stroke(Stroke::NONE),
        )
    })
    .inner
}

/// A square icon button; the frame appears on hover and when pressed.
#[allow(dead_code)] // compact icon slot helper retained for W-13/W-14
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, tooltip: &str) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(vec2(CONTROL_HEIGHT, CONTROL_HEIGHT), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), tooltip)
    });
    if ui.is_rect_visible(rect) {
        if response.hovered() || response.is_pointer_button_down_on() {
            ui.painter().rect_filled(rect, CONTROL_RADIUS, pal().hover);
        }
        let color = if !ui.is_enabled() {
            pal().disabled
        } else if response.hovered() {
            pal().text
        } else {
            pal().muted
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
        .fill(pal().surface)
        .stroke(Stroke::new(1.0, pal().line))
        .corner_radius(PANEL_RADIUS)
        .inner_margin(egui::Margin::symmetric(16, 14))
}

/// A small rounded label, as the desktop's device rows use it.
pub fn chip(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    let max_text_w = (ui.available_width() - 16.0).clamp(16.0, 260.0);
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        FontId::proportional(TINY),
        color,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_text_w);
    let galley = ui.painter().layout_job(job);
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

/// The frame every non-viewer page draws in: the page background, the shared
/// margin, and no bottom margin (the scroll area keeps its own).
///
/// `width` is the panel the page has to fill. Past [`theme::COLUMN_WIDTH`] the
/// side margins grow so the page stays a column in the middle: a phone held
/// sideways hands a page twice the width it was drawn for, and a row stretched
/// across all of it puts the device's name and its id at opposite edges of the
/// screen.
pub fn page_frame(width: f32) -> egui::Frame {
    let side = column_margin(width);
    egui::Frame::new()
        .fill(super::theme::BG)
        .inner_margin(egui::Margin {
            left: side as i8,
            right: side as i8,
            top: 20,
            bottom: 0,
        })
}

/// Wide multi-pane page frame (file manager dual-pane): keeps modest side
/// margins so an 800dp landscape window has enough content width for two panes,
/// while ultra-wide displays still centre within 1280dp.
#[allow(dead_code)] // Used by Android files_screen; kept cross-platform with page_frame.
pub fn page_frame_wide(width: f32) -> egui::Frame {
    let side = (width - 1280.0).max(0.0) * 0.5;
    let side = theme::PAGE_MARGIN.max(side);
    egui::Frame::new()
        .fill(super::theme::pal().bg)
        .inner_margin(egui::Margin {
            left: side as i8,
            right: side as i8,
            top: 20,
            bottom: 0,
        })
}

/// The side margin that holds a page `width` wide inside the column: the shared
/// margin until the screen is wider than the column, then whatever centres it.
pub fn column_margin(width: f32) -> f32 {
    let spare = (width - theme::COLUMN_WIDTH) / 2.0;
    theme::PAGE_MARGIN.max(spare)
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
            paint_icon(ui.painter(), rect, icon, pal().muted);
            ui.add_space(4.0);
            ui.label(RichText::new(title).color(pal().text));
            if !detail.is_empty() {
                ui.add(
                    egui::Label::new(RichText::new(detail).size(SMALL).color(pal().muted)).wrap(),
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
        pal().green
    } else if status == "offline" || status == "离线" {
        pal().muted
    } else {
        pal().amber
    }
}

/// A key/value line in a detail sheet, with a hairline under it. Tapping the
/// value toggles in-place full-text expansion (touch has no hover tooltip).
/// Returns true on click; expansion is stored in `Context` temp data by value key.
pub fn detail_row(ui: &mut egui::Ui, label: &str, value: &str) -> bool {
    let flag_id = egui::Id::new(("w12-detail-row-flag", label, value));
    let mut expanded = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(flag_id).unwrap_or(false));

    let label_galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(SMALL), pal().muted);
    let total_w = ui.available_width().max(48.0);
    let row_h = CONTROL_HEIGHT.max(48.0);
    let (rect, _) = ui.allocate_exact_size(vec2(total_w, row_h), Sense::hover());
    ui.painter().galley(
        egui::pos2(rect.left(), rect.center().y - label_galley.size().y * 0.5),
        label_galley,
        pal().muted,
    );

    let val_left = (rect.left() + label_w(ui, label) + 8.0).min(rect.right() - 48.0);
    let val_rect = egui::Rect::from_min_max(
        egui::pos2(val_left.max(rect.left()), rect.top()),
        egui::pos2(rect.right(), rect.bottom()),
    );
    let resp = ui.interact(val_rect, flag_id.with("value"), Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, value.to_owned())
    });
    if ui.is_rect_visible(val_rect) {
        let p = ui.painter().with_clip_rect(val_rect);
        let mut job = egui::text::LayoutJob::simple_singleline(
            value.to_owned(),
            FontId::proportional(SMALL),
            pal().text,
        );
        job.wrap.max_width = val_rect.width().max(16.0);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let galley = p.layout_job(job);
        let x = (val_rect.right() - galley.size().x).max(val_rect.left());
        p.galley(
            egui::pos2(x, val_rect.center().y - galley.size().y * 0.5),
            galley,
            pal().text,
        );
    }

    if resp.clicked() {
        expanded = !expanded;
        ui.ctx().data_mut(|d| d.insert_temp(flag_id, expanded));
        ui.ctx().request_repaint();
    }

    if expanded {
        let avail = ui.available_width().max(32.0);
        let galley = ui.painter().layout(
            value.to_owned(),
            FontId::proportional(SMALL),
            pal().text,
            avail,
        );
        let h = galley.size().y.max(24.0);
        let (erect, eresp) = ui.allocate_exact_size(vec2(avail, h), Sense::click());
        eresp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Label, true, value.to_owned())
        });
        if ui.is_rect_visible(erect) {
            ui.painter().galley(erect.min, galley, pal().text);
        }
        if eresp.clicked() {
            expanded = false;
            ui.ctx().data_mut(|d| d.insert_temp(flag_id, false));
        }
    }
    ui.painter().hline(
        rect.x_range(),
        ui.min_rect().bottom() + 2.0,
        Stroke::new(0.5, pal().line),
    );
    ui.add_space(8.0);
    expanded
}

fn label_w(ui: &egui::Ui, label: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(SMALL), pal().muted)
        .size()
        .x
}

/// The back control at the head of a detail page: an arrow and the name of
/// the page it returns to, in the same place a thumb rests. It replaces a
/// chrome-less arrow in the top-right corner, which was both hard to reach and
/// ambiguous next to the page title.
pub fn back_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let galley =
        ui.painter()
            .layout_no_wrap(label.into(), FontId::proportional(theme::BODY), pal().text);
    let height = CONTROL_HEIGHT;
    let width = galley.size().x + height + 8.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    if ui.is_rect_visible(rect) {
        let lit = response.hovered() || response.is_pointer_button_down_on();
        if lit {
            ui.painter().rect_filled(rect, CONTROL_RADIUS, pal().hover);
        }
        let color = if lit { pal().text } else { pal().muted };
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
        ui.label(RichText::new(label).size(SMALL).color(pal().muted));
        ui.with_layout(egui::Layout::right_to_left(Align::Min), |ui| {
            let mut text = RichText::new(value)
                .size(SMALL)
                .monospace()
                .color(pal().text);
            if value.is_empty() {
                text = text.color(pal().muted);
            }
            ui.add(egui::Label::new(text).wrap());
        });
    });
    let rect = ui.min_rect();
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() + 5.0,
        Stroke::new(0.5, pal().line),
    );
    ui.add_space(9.0);
}

/// A row that opens something: a title, an optional detail line and a value on
/// the right. The whole row is the tap target, the way a settings list works on
/// a phone.
pub fn nav_row(
    ui: &mut egui::Ui,
    icon: Icon,
    title: &str,
    detail: &str,
    value: &str,
) -> egui::Response {
    let height = if detail.is_empty() {
        ROW_STEP
    } else {
        ROW_STEP + 14.0
    };
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    if response.is_pointer_button_down_on() || response.hovered() {
        ui.painter().rect_filled(rect, CONTROL_RADIUS, pal().hover);
    }
    let icon_box = Rect::from_center_size(
        egui::pos2(rect.left() + 12.0 + 11.0, rect.center().y),
        vec2(22.0, 22.0),
    );
    paint_icon(ui.painter(), icon_box, icon, pal().muted);

    let text_left = icon_box.right() + 14.0;
    let value_color = if value.is_empty() {
        pal().muted
    } else {
        pal().text
    };
    let value_max_w = (rect.width() * 0.42).max(16.0);
    let mut vjob = egui::text::LayoutJob::simple_singleline(
        value.to_owned(),
        FontId::proportional(SMALL),
        value_color,
    );
    vjob.wrap = egui::text::TextWrapping::truncate_at_width(value_max_w);
    let galley = ui.painter().layout_job(vjob);
    let value_draw_w = if value.is_empty() {
        0.0
    } else {
        galley.size().x
    };
    let text_right = (rect.right()
        - 12.0
        - if value_draw_w > 0.0 {
            value_draw_w + 12.0
        } else {
            0.0
        })
    .max(text_left + 16.0);
    let mut text = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                egui::pos2(text_left, rect.top() + 9.0),
                egui::pos2(text_right, rect.bottom() - 9.0),
            ))
            .layout(egui::Layout::top_down(Align::Min)),
    );
    // Labels only: the 46 px interact size the theme reserves for controls a
    // finger hits would push the second line out of the row.
    text.spacing_mut().interact_size.y = 0.0;
    text.spacing_mut().item_spacing.y = 3.0;
    text.add(egui::Label::new(RichText::new(title).color(pal().text)).truncate());
    if !detail.is_empty() {
        text.add(egui::Label::new(RichText::new(detail).size(SMALL).color(pal().muted)).truncate());
    }

    if value_draw_w > 0.0 {
        ui.painter().galley(
            egui::pos2(
                rect.right() - 12.0 - value_draw_w,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            value_color,
        );
    }
    response
}

/// The height of a one-line [`nav_row`].
const ROW_STEP: f32 = 52.0;

/// A segmented choice: one option per segment, the chosen one filled with the
/// accent. Returns the option that was tapped, if any.
pub fn segmented<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    options: &[(T, String)],
    chosen: T,
) -> Option<T> {
    let mut tapped = None;
    let width = ui.available_width();
    let gap_x = ui.spacing().item_spacing.x.max(8.0);
    let gap_y = ui.spacing().item_spacing.y.max(8.0);
    let segment = ((width - gap_x * (options.len().saturating_sub(1) as f32))
        / options.len().max(1) as f32)
        .max(48.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap_x, gap_y);
        for (value, label) in options {
            let (rect, response) =
                ui.allocate_exact_size(vec2(segment, CONTROL_HEIGHT.max(48.0)), Sense::click());
            let picked = *value == chosen;
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, picked, label)
            });
            if ui.is_rect_visible(rect) {
                let fill = if picked {
                    pal().primary_fill
                } else if response.is_pointer_button_down_on() {
                    pal().active
                } else if response.hovered() {
                    pal().hover
                } else {
                    pal().surface
                };
                ui.painter().rect_filled(rect, CONTROL_RADIUS, fill);
                ui.painter().rect_stroke(
                    rect,
                    CONTROL_RADIUS,
                    Stroke::new(
                        if picked { 1.5 } else { 1.0 },
                        if picked {
                            pal().border_focus
                        } else {
                            pal().line
                        },
                    ),
                    StrokeKind::Inside,
                );
                let color = if picked { Color32::WHITE } else { pal().text };
                if picked {
                    let cy = rect.center().y;
                    let ck = Stroke::new(2.0, Color32::WHITE);
                    ui.painter().line_segment(
                        [
                            egui::pos2(rect.left() + 5.0, cy),
                            egui::pos2(rect.left() + 8.5, cy + 3.5),
                        ],
                        ck,
                    );
                    ui.painter().line_segment(
                        [
                            egui::pos2(rect.left() + 8.5, cy + 3.5),
                            egui::pos2(rect.left() + 14.0, cy - 4.0),
                        ],
                        ck,
                    );
                }
                let t_left = rect.left() + if picked { 18.0 } else { 6.0 };
                let t_w = (rect.right() - 6.0 - t_left).max(4.0);
                let mut job = egui::text::LayoutJob::simple_singleline(
                    label.clone(),
                    FontId::proportional(theme::SMALL.max(13.0)),
                    color,
                );
                job.wrap = egui::text::TextWrapping::truncate_at_width(t_w);
                let galley = ui.painter().layout_job(job);
                let gx = t_left + ((t_w - galley.size().x) * 0.5).max(0.0);
                ui.painter().with_clip_rect(rect).galley(
                    egui::pos2(gx, rect.center().y - galley.size().y / 2.0),
                    galley,
                    color,
                );
            }
            if response.clicked() && !picked {
                tapped = Some(*value);
            }
        }
    });
    tapped
}

/// A section's heading: its name on the left, an optional readout on the
/// right, on a row as tall as one line of small text.
///
/// The row is given its height on purpose: a `horizontal` inherits the theme's
/// 46 px interact size from the controls a finger hits, which would make a
/// heading as tall as a button.
pub fn section_header(ui: &mut egui::Ui, title: &str, note: &str) {
    let height = ui.fonts_mut(|fonts| fonts.row_height(&egui::FontId::proportional(SMALL)));
    ui.add_space(2.0);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), height),
        egui::Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().interact_size.y = 0.0;
            ui.label(RichText::new(title).size(SMALL).color(pal().muted));
            if !note.is_empty() {
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(note).size(SMALL).color(pal().muted))
                            .truncate(),
                    );
                });
            }
        },
    );
    ui.add_space(6.0);
}

/// A labelled section: the heading above whatever `content` draws, and an
/// optional short value on the right of that heading.
///
/// The value is where a live readout belongs — what the host is actually
/// sending, what the custom bitrate is set to. A paragraph under the card said
/// the same thing in a sentence, and six of them added up to a page twice the
/// height of the choices it held.
pub fn section(ui: &mut egui::Ui, title: &str, note: &str, content: impl FnOnce(&mut egui::Ui)) {
    section_header(ui, title, note);
    card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 8.0;
        content(ui);
    });
    ui.add_space(12.0);
}

/// The secondary action: a surface fill with a hairline, filling the row. It
/// sits under the primary one for the choice that is not the main path.
pub fn secondary_row(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let width = ui.available_width();
    ui.add_sized(
        [width, CONTROL_HEIGHT],
        egui::Button::new((
            egui::Atom::grow(),
            RichText::new(label).color(pal().text),
            egui::Atom::grow(),
        ))
        .gap(0.0)
        .fill(pal().surface)
        .stroke(Stroke::new(1.0, pal().line)),
    )
}

/// A secondary button with an exact allocated size (for fixed-height rows
/// where >=48dp touch targets and stable positions are required).
pub fn sized_button(ui: &mut egui::Ui, label: &str, size: egui::Vec2) -> egui::Response {
    ui.add_sized(
        size,
        egui::Button::new((
            egui::Atom::grow(),
            RichText::new(label).size(theme::SMALL).color(pal().text),
            egui::Atom::grow(),
        ))
        .gap(0.0)
        .truncate()
        .fill(pal().surface)
        .stroke(Stroke::new(1.0, pal().line)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page keeps its column. A phone upright gets the shared margin; a phone
    /// lying down is wider than the column, so the margins grow to centre it —
    /// the content still comes out the column's width, not the screen's.
    #[test]
    fn a_wide_screen_centres_the_page_column() {
        assert!((column_margin(411.0) - theme::PAGE_MARGIN).abs() < 0.01);
        assert!((column_margin(theme::COLUMN_WIDTH) - theme::PAGE_MARGIN).abs() < 0.01);

        let sideways = 891.0;
        let side = column_margin(sideways);
        assert!(side > theme::PAGE_MARGIN);
        let content = sideways - 2.0 * side;
        assert!((content - theme::COLUMN_WIDTH).abs() < 0.01);
    }

    #[test]
    fn busy_submit_row_draws_animated_spinner_and_stage_label() {
        fn draw_at(time: f64) -> egui::FullOutput {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let input = egui::RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(411.0, 200.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    submit_row(ui, "正在验证账号…", true, false);
                });
            });
            out.textures_delta.clear();
            out
        }

        fn has_label(shape: &egui::Shape, needle: &str) -> bool {
            match shape {
                egui::Shape::Text(t) => t.galley.text() == needle,
                egui::Shape::Vec(v) => v.iter().any(|s| has_label(s, needle)),
                _ => false,
            }
        }
        fn spinner_points(shape: &egui::Shape) -> Vec<egui::Pos2> {
            match shape {
                egui::Shape::Vec(v) => v.iter().flat_map(spinner_points).collect(),
                egui::Shape::Path(p) if p.points.len() >= 8 => p.points.clone(),
                _ => Vec::new(),
            }
        }

        let a = draw_at(0.2);
        let b = draw_at(0.9);
        assert!(
            a.shapes
                .iter()
                .any(|c| has_label(&c.shape, "正在验证账号…")),
            "busy button must keep its stage text"
        );
        let pa = a.shapes.iter().find_map(|c| {
            let p = spinner_points(&c.shape);
            (!p.is_empty()).then_some(p)
        });
        let pb = b.shapes.iter().find_map(|c| {
            let p = spinner_points(&c.shape);
            (!p.is_empty()).then_some(p)
        });
        assert!(
            pa.is_some() && pb.is_some(),
            "real spinner arc must be drawn"
        );
        assert_ne!(pa, pb, "spinner angle must follow time, not a static arc");
    }
}
