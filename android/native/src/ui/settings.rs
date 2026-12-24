//! The viewing settings page: what this phone asks the host to send.
//!
//! Ergonomics follow the desktop settings and viewer stream menu
//! (`src/application/app/view/settings.rs` and
//! `src/application/viewer/stream_menu.rs`): grouped category navigation with
//! its own scroll position per category, single-row choice lists with a
//! checkmark, value rows that drill into a focused choice page (`›`), and
//! right-aligned pill switches whose whole row is tappable. Rows that are not
//! available stay visible, disabled, with the reason beside them.
//!
//! Pure egui over `ui::transport` types so `tools/ui-preview` renders the
//! page off-device without the protocol crate.

use crate::ui::theme::pal;
use egui::{Align, RichText, Stroke, vec2};

use super::controls;
use super::icons::Icon;
use super::theme::{self, SMALL};
use super::transport::{Model, Tier};
use crate::prefs::FOLLOW_SCREEN_FPS;

/// Top-level category tabs of the settings page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Category {
    #[default]
    Quality,
    Codec,
    Sound,
    Extra,
}

impl Category {
    pub const ALL: [Self; 4] = [Self::Quality, Self::Codec, Self::Sound, Self::Extra];

    pub fn label(self) -> &'static str {
        match self {
            Self::Quality => crate::i18n::settings::settings_t(crate::i18n::lang()).cat_quality,
            Self::Codec => crate::i18n::settings::settings_t(crate::i18n::lang()).cat_codec,
            Self::Sound => crate::i18n::settings::settings_t(crate::i18n::lang()).cat_sound,
            Self::Extra => crate::i18n::settings::settings_t(crate::i18n::lang()).cat_extra,
        }
    }
}

/// Drill-down choice pages (the desktop `stream_menu` `Page` equivalents).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subpage {
    Codec,
    WeakNetwork,
}

impl Subpage {
    pub fn title(self) -> &'static str {
        match self {
            Self::Codec => crate::i18n::settings::settings_t(crate::i18n::lang()).subpage_codec,
            Self::WeakNetwork => {
                crate::i18n::settings::settings_t(crate::i18n::lang()).subpage_weak_network
            }
        }
    }
}

/// What the page asked for.
#[derive(Default, PartialEq, Eq)]
pub struct SettingsAction {
    pub back: bool,
    /// The link was asked for: the caller puts it on the clipboard.
    pub copy_link: bool,
    /// Open the weak-network choice subpage.
    pub open_weak: bool,
    /// Select the lossless 4:4:4 quality tier.
    pub pick_lossless: bool,
    pub clear_lossless: bool,
}

/// Frame rate shortcuts. Only zero means "follow the screen".
const FRAME_RATES: [u32; 5] = [0, 30, 60, 90, 144];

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
            if controls::back_button(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).back,
            )
            .clicked()
            {
                action.back = true;
            }
            ui.add_space(10.0);
            ui.label(
                RichText::new(title)
                    .size(theme::SECTION)
                    .strong()
                    .family(theme::bold_family_for(ui.ctx())),
            );
        },
    );
    ui.add_space(4.0);
    action
}

/// The four-category bar shown below the header: one row, never wrapping.
pub fn category_bar(ui: &mut egui::Ui, current: &mut Category) -> bool {
    let width = ui.available_width();
    let gap = 8.0;
    let segment = ((width - gap * 3.0) / 4.0).max(48.0);
    let mut changed = false;
    ui.allocate_ui_with_layout(
        vec2(width, theme::CONTROL_HEIGHT),
        egui::Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for category in Category::ALL {
                let picked = *current == category;
                let label = category.label();
                let response = ui.add(
                    egui::Button::new(RichText::new(label).size(theme::BODY).color(if picked {
                        pal().primary_button_text()
                    } else {
                        pal().text
                    }))
                    .min_size(vec2(segment, theme::CONTROL_HEIGHT))
                    .fill(if picked {
                        pal().primary_fill
                    } else {
                        pal().surface
                    })
                    .stroke(Stroke::new(
                        if picked { 1.5 } else { 1.0 },
                        if picked {
                            pal().border_focus
                        } else {
                            pal().line
                        },
                    )),
                );
                if response.clicked() && !picked {
                    *current = category;
                    changed = true;
                }
            }
        },
    );
    ui.add_space(8.0);
    changed
}

fn draw_checkmark(painter: &egui::Painter, rect: egui::Rect) {
    let origin = rect.left_center() + vec2(17.0, 0.0);
    let stroke = Stroke::new(2.0, pal().checkmark_color());
    painter.line_segment([origin + vec2(-4.0, 0.0), origin + vec2(-0.5, 3.2)], stroke);
    painter.line_segment([origin + vec2(-0.5, 3.2), origin + vec2(5.5, -3.8)], stroke);
}

fn draw_chevron(painter: &egui::Painter, rect: egui::Rect) {
    let center = rect.right_center() - vec2(15.0, 0.0);
    let stroke = Stroke::new(1.5, pal().muted);
    painter.line_segment([center + vec2(-2.5, -4.5), center + vec2(2.0, 0.0)], stroke);
    painter.line_segment([center + vec2(2.0, 0.0), center + vec2(-2.5, 4.5)], stroke);
}

fn single_line_job(
    text: &str,
    size: f32,
    color: egui::Color32,
    max_width: f32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        egui::FontId::proportional(size),
        color,
    );
    job.wrap.max_width = max_width.max(0.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job
}

/// Touch-sized port of the desktop viewer menu `menu_row`.
///
/// Left: label (with a 28pt gutter for a checkmark when `selected` is Some).
/// Right: current value/detail in muted text capped at 45% of the row width,
/// plus an optional chevron. Label and detail never overlap.
pub fn menu_row(
    ui: &mut egui::Ui,
    label: &str,
    detail: &str,
    selected: Option<bool>,
    enabled: bool,
    more: bool,
) -> egui::Response {
    let enabled = enabled && ui.is_enabled();
    let width = ui.available_width();
    let font_scale = theme::current_font_scale(ui.ctx());
    let body_pt = crate::metrics::scaled_font_size(theme::BODY, font_scale);
    let small_pt = crate::metrics::scaled_font_size(SMALL, font_scale);
    let label_color = if enabled { pal().text } else { pal().disabled };
    let detail_color = pal().reason_text();

    let left_gutter = if selected.is_some() { 36.0 } else { 12.0 };
    let right_margin = if more { 32.0 } else { 12.0 };
    let content_w = (width - left_gutter - right_margin).max(0.0);
    let pad_y = 8.0;
    let gap = 14.0_f32;

    let detail_nat_w = if detail.is_empty() {
        0.0
    } else {
        ui.painter()
            .layout_no_wrap(
                detail.to_owned(),
                egui::FontId::proportional(small_pt),
                detail_color,
            )
            .size()
            .x
    };
    let detail_col_w = detail_nat_w.min(content_w * 0.45);
    let label_col_w = (content_w
        - if detail_col_w > 0.0 {
            detail_col_w + gap
        } else {
            0.0
        })
    .max(0.0);

    let stack =
        crate::metrics::should_stack_detail(label_col_w, detail_col_w, content_w, font_scale, gap)
            || (!detail.is_empty() && content_w >= 72.0 && label_col_w < 72.0);

    let (label_g, detail_g, content_h) = if stack {
        let lg = ui.painter().layout_job(controls::wrapped_text_job(
            label,
            egui::FontId::proportional(body_pt),
            label_color,
            content_w.max(1.0),
            usize::MAX,
        ));
        let dg = if detail.is_empty() {
            None
        } else {
            Some(ui.painter().layout_job(controls::wrapped_text_job(
                detail,
                egui::FontId::proportional(small_pt),
                detail_color,
                content_w.max(1.0),
                usize::MAX,
            )))
        };
        let dh = dg.as_ref().map_or(0.0, |g| g.size().y);
        let ch = lg.size().y + if dh > 0.0 { gap + dh } else { 0.0 };
        (lg, dg, ch)
    } else {
        let lg = ui.painter().layout_job(single_line_job(
            label,
            body_pt,
            label_color,
            label_col_w.max(1.0),
        ));
        let dg = if detail.is_empty() {
            None
        } else {
            Some(ui.painter().layout_job(single_line_job(
                detail,
                small_pt,
                detail_color,
                detail_col_w.max(1.0),
            )))
        };
        let ch = lg.size().y.max(dg.as_ref().map_or(0.0, |g| g.size().y));
        (lg, dg, ch)
    };

    let row_h = crate::metrics::elastic_row_height(content_h, 48.0, pad_y);
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, row_h),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            if selected.is_some() {
                egui::WidgetType::RadioButton
            } else {
                egui::WidgetType::Button
            },
            enabled,
            selected.unwrap_or(false),
            label,
        )
    });
    if ui.is_rect_visible(rect) {
        if crate::metrics::menu_row_paints_selection(selected, enabled) {
            ui.painter()
                .rect_filled(rect, theme::CONTROL_RADIUS, pal().selection);
            ui.painter().rect_stroke(
                rect,
                theme::CONTROL_RADIUS,
                Stroke::new(1.5, pal().border_focus),
                egui::StrokeKind::Inside,
            );
        } else if response.hovered() && enabled {
            ui.painter()
                .rect_filled(rect, theme::CONTROL_RADIUS, pal().hover);
        }
        if selected == Some(true) {
            draw_checkmark(ui.painter(), rect);
        }
        let content_rect = egui::Rect::from_min_max(
            egui::pos2(rect.left() + left_gutter, rect.top()),
            egui::pos2(rect.left() + left_gutter + content_w, rect.bottom()),
        );
        let dsize = detail_g.as_ref().map_or(egui::Vec2::ZERO, |g| g.size());
        let (lrect, drect) = controls::row_label_detail_rects(
            content_rect,
            label_g.size(),
            dsize,
            0.0,
            pad_y,
            gap,
            stack,
        );
        ui.painter().galley(lrect.left_top(), label_g, label_color);
        if let Some(dg) = detail_g {
            if dg.size().x > 0.0 {
                ui.painter().galley(drect.left_top(), dg, detail_color);
            }
        }
        if more {
            draw_chevron(ui.painter(), rect);
        }
    }
    let response = controls::annotate(
        response,
        label,
        crate::a11y_core::A11yRole::Button,
        None,
        selected.unwrap_or(false),
    );
    response
}

/// Hairline separator inset from the card edges between list rows.
pub fn row_separator(ui: &mut egui::Ui) {
    // Draw directly without a widget rect: a 1pt hover rect inherits the theme's
    // 46pt minimum interact height and inflates every list row by ~50pt.
    let cursor = ui.cursor();
    let y = cursor.top();
    ui.painter().line_segment(
        [
            egui::pos2(cursor.left() + 12.0, y),
            egui::pos2(cursor.right() - 12.0, y),
        ],
        Stroke::new(1.0, pal().line),
    );
    ui.add_space(2.0);
}

/// Compact grouped list card: rows stack edge-to-edge with hairline separators
/// instead of each row carrying an 8pt gap and heavy card padding.
pub fn settings_group(
    ui: &mut egui::Ui,
    title: &str,
    note: &str,
    content: impl FnOnce(&mut egui::Ui),
) {
    controls::section_header(ui, title, note);
    controls::card()
        .inner_margin(egui::Margin::symmetric(4, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            content(ui);
        });
    ui.add_space(10.0);
}
fn switch_toggle_queue_id() -> egui::Id {
    egui::Id::new("yonder-settings-switch-toggles")
}

/// Drain switch toggle states queued by `switch_row` during this frame so the
/// root module can emit `ToggleOn`/`ToggleOff` haptics without `ui/` touching JNI.
pub fn take_switch_toggles(ctx: &egui::Context) -> Vec<bool> {
    let id = switch_toggle_queue_id();
    ctx.data_mut(|d| {
        let q = d.get_temp::<Vec<bool>>(id).unwrap_or_default();
        if !q.is_empty() {
            d.insert_temp(id, Vec::<bool>::new());
        }
        q
    })
}

/// Touch-sized port of the desktop `switch_row`: the whole row toggles the
/// switch, label and hint sit on the left, the pill switch on the right.
pub fn switch_row(
    ui: &mut egui::Ui,
    label: &str,
    hint: &str,
    value: &mut bool,
    enabled: bool,
) -> egui::Response {
    let enabled = enabled && ui.is_enabled();
    let width = ui.available_width();
    let track_size = vec2(42.0, 25.0);
    let font_scale = theme::current_font_scale(ui.ctx());
    let label_pt = crate::metrics::scaled_font_size(theme::BODY, font_scale);
    let hint_pt = crate::metrics::scaled_font_size(SMALL, font_scale);
    // Right switch track lives inside a fixed 48dp-wide slot; text column stops
    // at least 12dp before that slot so track and text can never overlap.
    let track_center_off_from_right = 14.0 + track_size.x / 2.0;
    let text_right_from_right = track_center_off_from_right + 24.0 + 12.0;
    let text_width = (width - 12.0 - text_right_from_right).max(24.0);
    let label_color = if enabled { pal().text } else { pal().disabled };
    let label_galley = ui.painter().layout_job(controls::wrapped_text_job(
        label,
        egui::FontId::proportional(label_pt),
        label_color,
        text_width,
        usize::MAX,
    ));
    let hint_galley = if hint.is_empty() {
        None
    } else {
        Some(ui.painter().layout_job(controls::wrapped_text_job(
            hint,
            egui::FontId::proportional(hint_pt),
            pal().reason_text(),
            text_width,
            usize::MAX,
        )))
    };
    let text_h = label_galley.size().y + hint_galley.as_ref().map_or(0.0, |hg| 4.0 + hg.size().y);
    let row_height = crate::metrics::elastic_row_height(text_h, 50.0, 7.0);
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, row_height),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let mut response = controls::annotate(
        response,
        label,
        crate::a11y_core::A11yRole::Toggle,
        Some(*value),
        false,
    );
    if enabled && response.clicked() {
        *value = !*value;
        response.mark_changed();
        let id = switch_toggle_queue_id();
        ui.ctx().data_mut(|d| {
            let mut q = d.get_temp::<Vec<bool>>(id).unwrap_or_default();
            q.push(*value);
            d.insert_temp(id, q);
        });
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, *value, label)
    });
    if ui.is_rect_visible(rect) {
        if enabled && response.hovered() {
            ui.painter()
                .rect_filled(rect, theme::CONTROL_RADIUS, pal().hover);
        }
        let text_area = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 12.0, rect.top()),
            egui::pos2(rect.left() + 12.0 + text_width, rect.bottom()),
        );
        let dsize = hint_galley.as_ref().map_or(egui::Vec2::ZERO, |g| g.size());
        let (lrect, hrect) = controls::row_label_detail_rects(
            text_area,
            label_galley.size(),
            dsize,
            0.0,
            7.0,
            4.0,
            true,
        );
        ui.painter()
            .galley(lrect.left_top(), label_galley, label_color);
        if let Some(hg) = hint_galley {
            ui.painter()
                .galley(hrect.left_top(), hg, pal().reason_text());
        }
        let track = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 14.0 - track_size.x / 2.0, rect.center().y),
            track_size,
        );
        let track_color = if !enabled {
            pal().line
        } else if *value {
            pal().primary_fill
        } else {
            pal().hover
        };
        ui.painter().rect_filled(track, 12.0, track_color);
        ui.painter().rect_stroke(
            track,
            12.0,
            Stroke::new(1.0, pal().line),
            egui::StrokeKind::Inside,
        );
        let center = egui::pos2(
            if *value {
                track.right() - 12.5
            } else {
                track.left() + 12.5
            },
            track.center().y,
        );
        ui.painter().circle_filled(
            center,
            9.0,
            if enabled || *value {
                egui::Color32::WHITE
            } else {
                pal().muted
            },
        );
    }
    response
}

/// Desktop-style form row: label and hint on the left, right-aligned control.
pub fn form_row(ui: &mut egui::Ui, label: &str, hint: &str, content: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(48.0);
        let label_width = (ui.available_width() * 0.52).max(110.0);
        ui.allocate_ui_with_layout(
            vec2(label_width, 48.0),
            egui::Layout::top_down(Align::Min),
            |ui| {
                ui.spacing_mut().interact_size.y = 0.0;
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(
                    RichText::new(label)
                        .size(theme::BODY)
                        .color(if ui.is_enabled() {
                            pal().text
                        } else {
                            pal().disabled
                        }),
                );
                if !hint.is_empty() {
                    ui.add(
                        egui::Label::new(RichText::new(hint).size(SMALL).color(pal().muted)).wrap(),
                    );
                }
            },
        );
        ui.with_layout(egui::Layout::right_to_left(Align::Center), content);
    });
}

/// Fixed temp-data key: whether any numeric rate editor still has an open draft.
pub(crate) fn rate_draft_open_id() -> egui::Id {
    egui::Id::new("settings-rate-draft-open")
}

/// Fixed temp-data key: Back asked the open numeric draft to commit this frame.
pub(crate) fn force_commit_draft_id() -> egui::Id {
    egui::Id::new("settings-force-commit-draft")
}

/// A tap opens a native numeric field (`FieldOverlay`), leaving swipes to the
/// surrounding scroll area. Only explicit Done / IME commit (or Back's forced
/// commit) writes `*value`; out-of-range or non-integer input keeps the draft
/// open with an error in the fixed supporting slot (never silent clamp).
pub(crate) fn rate_editor(
    ui: &mut egui::Ui,
    value: &mut u32,
    range: std::ops::RangeInclusive<u32>,
    unit: &'static str,
) {
    use crate::native_fields::{self, NativeFieldKind};

    let (min, max) = (*range.start(), *range.end());
    let key = native_fields::numeric_field_key(unit);
    let id = ui.make_persistent_id(("settings-rate", unit));
    let lang_en = native_fields::lang_en(ui.ctx());

    let Some(mut draft) = ui.data_mut(|data| data.get_temp::<String>(id)) else {
        ui.horizontal(|ui| {
            let side = theme::CONTROL_HEIGHT;
            let width =
                (ui.available_width() - 2.0 * (side + ui.spacing().item_spacing.x)).max(side);
            ui.spacing_mut().button_padding.x = 8.0;
            let step =
                |label: &'static str| egui::Button::new(label).min_size(egui::Vec2::splat(side));
            let less = ui.add_enabled(*value > min, step("−")).clicked();
            let label = if min == 0 && *value == 0 {
                crate::i18n::settings::settings_t(crate::i18n::lang())
                    .follow_screen
                    .to_owned()
            } else {
                format!("{value}{unit}")
            };
            if ui
                .add_sized([width, side], egui::Button::new(label))
                .clicked()
            {
                ui.data_mut(|data| data.insert_temp(id, value.to_string()));
                native_fields::clear_field_error(ui.ctx(), &key);
                native_fields::set_native_draft_open(ui.ctx(), &key, true);
                native_fields::request_focus(ui.ctx(), &key);
                ui.ctx()
                    .data_mut(|d| d.insert_temp(rate_draft_open_id(), true));
            }
            let more = ui.add_enabled(*value < max, step("+")).clicked();
            if less || more {
                *value = value
                    .saturating_add_signed(if less { -1 } else { 1 })
                    .clamp(min, max);
            }
        });
        return;
    };

    let force_commit = ui.ctx().data(|data| {
        data.get_temp::<bool>(force_commit_draft_id())
            .unwrap_or(false)
    });
    let mut draft_open = true;
    let side = theme::CONTROL_HEIGHT;
    let label = format!("{value}{unit}");
    let hint_str = format!("{min}–{max}");
    let desc_str = label.clone();

    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.spacing_mut().button_padding.x = 6.0;
            let unit_w = 34.0;
            let field_w = (ui.available_width() - 2.0 * side - unit_w - 3.0 * 6.0).max(48.0);
            let step = |l: &'static str| egui::Button::new(l).min_size(egui::Vec2::splat(side));
            let less = ui.add_enabled(*value > min, step("−")).clicked();
            let response = controls::native_field_slot(
                ui,
                &key,
                id,
                egui::vec2(field_w, side),
                NativeFieldKind::Numeric,
                &hint_str,
                &desc_str,
                &mut draft,
                false,
                false,
                true,
                true,
                false,
            );
            if response.changed() {
                native_fields::clear_field_error(ui.ctx(), &key);
            }
            ui.add_sized(
                [unit_w, side],
                egui::Label::new(
                    RichText::new(unit.trim())
                        .size(theme::SMALL)
                        .color(pal().muted),
                ),
            );
            let more = ui.add_enabled(*value < max, step("+")).clicked();
            if less || more {
                let base = draft.trim().parse::<u32>().unwrap_or(*value);
                let next = if less {
                    base.saturating_sub(1)
                } else {
                    base.saturating_add(1)
                }
                .clamp(min, max);
                *value = next;
                draft = next.to_string();
                native_fields::clear_field_error(ui.ctx(), &key);
            }
            ui.data_mut(|data| data.insert_temp(id, draft.clone()));

            let commit_requested = force_commit || native_fields::take_commit(ui.ctx(), &key);
            if commit_requested {
                if let Some(err) = native_fields::numeric_draft_error(&draft, min, max, lang_en) {
                    native_fields::set_field_error(ui.ctx(), &key, &err);
                } else if let Ok(n) = draft.trim().parse::<u32>() {
                    *value = n;
                    draft_open = false;
                    ui.data_mut(|data| data.remove_temp::<String>(id));
                    native_fields::clear_field_error(ui.ctx(), &key);
                    native_fields::set_native_draft_open(ui.ctx(), &key, false);
                    native_fields::set_rate_draft_spec(ui.ctx(), None, &key);
                    native_fields::request_hide_ime(ui.ctx());
                    ui.ctx().memory_mut(|m| m.surrender_focus(id));
                }
            }

            let err = native_fields::field_error(ui.ctx(), &key);
            let is_err = !err.is_empty();
            let text = if is_err { err } else { hint_str.clone() };
            let w = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 18.0), egui::Sense::hover());
            if ui.is_rect_visible(rect) {
                let painter = ui.painter().with_clip_rect(rect);
                painter.text(
                    rect.left_center(),
                    egui::Align2::LEFT_CENTER,
                    text,
                    egui::FontId::proportional(theme::TINY),
                    if is_err { pal().red } else { pal().muted },
                );
            }
        });
    });

    if draft_open {
        ui.ctx()
            .data_mut(|d| d.insert_temp(rate_draft_open_id(), true));
        native_fields::set_rate_draft_spec(
            ui.ctx(),
            Some(native_fields::RateDraftSpec {
                key: key.clone(),
                draft_id: id,
                min,
                max,
                unit: unit.to_owned(),
            }),
            &key,
        );
    }
}

fn rate_presets(ui: &mut egui::Ui, value: &mut u32, choices: &[u32], max: u32) {
    let items: Vec<u32> = choices.iter().copied().filter(|&p| p <= max).collect();
    if items.is_empty() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        let gap = 8.0;
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        let avail = ui.available_width();
        let columns = crate::metrics::grid_columns(avail, 48.0, gap, 4).min(items.len());
        let width = crate::metrics::cell_width(avail, columns, gap)
            .floor()
            .max(48.0);
        for &preset in &items {
            let label = if preset == 0 {
                crate::i18n::settings::settings_t(crate::i18n::lang())
                    .auto
                    .to_owned()
            } else {
                preset.to_string()
            };
            let (rect, response) = ui.allocate_exact_size(
                vec2(width, theme::CONTROL_HEIGHT.max(48.0)),
                egui::Sense::click(),
            );
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Button,
                    ui.is_enabled(),
                    preset == *value,
                    &label,
                )
            });
            let picked = preset == *value;
            if ui.is_rect_visible(rect) {
                ui.painter().rect_filled(
                    rect,
                    theme::CONTROL_RADIUS,
                    if picked {
                        pal().primary_fill
                    } else {
                        pal().surface
                    },
                );
                ui.painter().rect_stroke(
                    rect,
                    theme::CONTROL_RADIUS,
                    Stroke::new(
                        if picked { 1.5 } else { 1.0 },
                        if picked {
                            pal().border_focus
                        } else {
                            pal().line
                        },
                    ),
                    egui::StrokeKind::Inside,
                );
                let color = if picked {
                    pal().primary_button_text()
                } else {
                    pal().text
                };
                let galley = ui.painter().layout_job(single_line_job(
                    &label,
                    SMALL.max(13.0),
                    color,
                    (rect.width() - 10.0).max(8.0),
                ));
                ui.painter().with_clip_rect(rect).galley(
                    egui::pos2(
                        rect.center().x - galley.size().x * 0.5,
                        rect.center().y - galley.size().y * 0.5,
                    ),
                    galley,
                    color,
                );
            }
            if response.clicked() {
                *value = preset;
            }
        }
    });
}

/// What the page shows that it does not edit directly.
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
    /// `yonder://` link equivalent to the choices on screen.
    pub link: String,
    /// What the last copy did, or why it could not; empty before the first.
    pub copy_note: String,
    /// Whether the phone's software 4:4:4 decoding switch allows Lossless.
    pub lossless_available: bool,
    /// Whether the currently stored stream uses Lossless.
    pub lossless_active: bool,
}

/// The Quality category body, modelled on the desktop viewer stream menu:
/// single-row quality tiers with checkmarks, inline custom bitrate and frame
/// rate steppers, a chevron row for weak-network preference, and the link.
pub fn body(ui: &mut egui::Ui, model: &mut Model, view: &Context<'_>) -> SettingsAction {
    let mut action = SettingsAction::default();
    let (effective, effective_fps, max_mbps) =
        (view.effective, view.effective_fps, view.max_mbps.max(1));
    if !view.error.is_empty() {
        controls::banner(ui, Icon::Alert, &view.error, pal().red);
        ui.add_space(8.0);
    }

    let quality_note = match (view.lossless_active, model.tier, effective) {
        (true, _, _) => crate::i18n::settings::settings_t(crate::i18n::lang())
            .lossless_selected
            .to_owned(),
        (false, Tier::Auto, Some(effective)) => {
            crate::i18n::settings::fmt_host_encoding_tier(crate::i18n::lang(), &(effective.label()))
        }
        _ => String::new(),
    };
    settings_group(
        ui,
        crate::i18n::settings::settings_t(crate::i18n::lang()).quality_tiers,
        &quality_note,
        |ui| {
            for (index, tier) in Tier::ALL.into_iter().enumerate() {
                if index > 0 {
                    row_separator(ui);
                }
                let detail = if tier == Tier::Custom {
                    format!("{} Mbps", model.mbps.max(1).min(max_mbps))
                } else if tier == Tier::Auto {
                    crate::i18n::settings::settings_t(crate::i18n::lang())
                        .auto_negotiate
                        .to_owned()
                } else {
                    String::new()
                };
                let selected = !view.lossless_active && model.tier == tier;
                if menu_row(
                    ui,
                    tier.label(),
                    &detail,
                    Some(selected),
                    true,
                    tier == Tier::Custom,
                )
                .clicked()
                {
                    if view.lossless_active {
                        action.clear_lossless = true;
                    }
                    if model.tier != tier {
                        model.tier = tier;
                        model.mbps = if tier == Tier::Custom {
                            model.mbps.max(20).min(max_mbps)
                        } else {
                            0
                        };
                    }
                }
            }
            row_separator(ui);
            let lossless_detail = if view.lossless_available {
                crate::i18n::settings::settings_t(crate::i18n::lang()).chroma_444_truecolor
            } else {
                crate::i18n::settings::settings_t(crate::i18n::lang()).lossless_needs_codec_page
            };
            if menu_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).lossless,
                lossless_detail,
                Some(view.lossless_active),
                view.lossless_available,
                false,
            )
            .clicked()
                && !view.lossless_active
            {
                action.pick_lossless = true;
            }
            if !view.lossless_available {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        crate::i18n::settings::settings_t(crate::i18n::lang()).lossless_codec_hint,
                    )
                    .size(theme::TINY)
                    .color(pal().muted),
                );
            }
        },
    );

    if model.tier == Tier::Custom {
        settings_group(
            ui,
            &crate::i18n::settings::fmt_bitrate_limit_title(crate::i18n::lang(), model.mbps),
            &crate::i18n::settings::fmt_bitrate_max_note(crate::i18n::lang(), max_mbps),
            |ui| {
                ui.add_space(4.0);
                rate_editor(ui, &mut model.mbps, 1..=max_mbps, " Mbps");
                ui.add_space(4.0);
                rate_presets(ui, &mut model.mbps, &bitrate_shortlist(), max_mbps);
                ui.add_space(4.0);
            },
        );
    }

    let fps_note = effective_fps
        .map(|fps| crate::i18n::settings::fmt_host_sending_fps(crate::i18n::lang(), fps))
        .unwrap_or_default();
    let fps_title = if model.fps == 0 {
        crate::i18n::settings::settings_t(crate::i18n::lang())
            .frame_rate_auto
            .to_owned()
    } else {
        crate::i18n::settings::fmt_frame_rate_fps(crate::i18n::lang(), model.fps)
    };
    settings_group(ui, &fps_title, &fps_note, |ui| {
        ui.add_space(4.0);
        rate_editor(ui, &mut model.fps, 0..=FOLLOW_SCREEN_FPS, " FPS");
        ui.add_space(4.0);
        rate_presets(ui, &mut model.fps, &FRAME_RATES, FOLLOW_SCREEN_FPS);
        ui.add_space(4.0);
    });

    settings_group(
        ui,
        crate::i18n::settings::settings_t(crate::i18n::lang()).weak_network_policy,
        "",
        |ui| {
            if menu_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).weak_network_reduce,
                model.weak.label(),
                None,
                true,
                true,
            )
            .clicked()
            {
                action.open_weak = true;
            }
        },
    );

    settings_group(
        ui,
        crate::i18n::settings::settings_t(crate::i18n::lang()).share_settings,
        view.device,
        |ui| {
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(
                    RichText::new(&view.link)
                        .size(SMALL)
                        .monospace()
                        .color(pal().text),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            if controls::secondary_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).copy_link,
            )
            .clicked()
            {
                action.copy_link = true;
            }
            if !view.copy_note.is_empty() {
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(view.copy_note.as_str())
                            .size(SMALL)
                            .color(pal().muted),
                    )
                    .wrap(),
                );
            }
            ui.add_space(6.0);
        },
    );

    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::MAX_CUSTOM_MBPS;
    use crate::ui::transport::Weak;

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
    }

    /// The frame rates the page offers are the levels the protocol takes, and
    /// "自动" is 0, not a made-up number.
    #[test]
    fn the_frame_rates_include_following_the_screen() {
        assert_eq!(FRAME_RATES[0], 0);
        assert!(FRAME_RATES.contains(&60));
        assert!(FRAME_RATES.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(FRAME_RATES.iter().all(|fps| *fps <= FOLLOW_SCREEN_FPS));
    }

    fn collect_text_rects(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(t) => {
                out.push((t.galley.text().to_owned(), t.visual_bounding_rect()));
            }
            egui::Shape::Vec(v) => {
                for s in v {
                    collect_text_rects(s, out);
                }
            }
            _ => {}
        }
    }

    fn run_form_frame(
        input: egui::RawInput,
        mut build: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut out = ctx.run_ui(input, |ui| build(ui));
        out.textures_delta.clear();
        out
    }

    fn run_clean(ctx: &egui::Context, input: egui::RawInput, mut build: impl FnMut(&mut egui::Ui)) {
        let mut out = ctx.run_ui(input, |ui| build(ui));
        out.textures_delta.clear();
    }

    fn phone_input() -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(360.0, 780.0),
            )),
            ..Default::default()
        }
    }

    #[test]
    fn menu_row_label_and_value_never_overlap_on_a_narrow_phone() {
        let mut out_texts = Vec::new();
        let frame = run_form_frame(phone_input(), |ui| {
            menu_row(
                ui,
                "这是一个很长的设置项名称用来验证窄屏不重叠",
                "被控端正在使用的非常长的编码名称",
                Some(true),
                true,
                true,
            );
        });
        for clipped in &frame.shapes {
            collect_text_rects(&clipped.shape, &mut out_texts);
        }
        let label = out_texts
            .iter()
            .find(|(s, _)| s.starts_with("这是一个很长"))
            .unwrap();
        let detail = out_texts
            .iter()
            .find(|(s, _)| s.starts_with("被控端正在使用"))
            .unwrap();
        assert!(
            label.1.right() <= detail.1.left(),
            "{label:?} vs {detail:?}"
        );
    }

    #[test]
    fn category_bar_is_one_row_and_switches_category_on_tap() {
        let mut cat = Category::Quality;
        let frame = run_form_frame(phone_input(), |ui| {
            category_bar(ui, &mut cat);
        });
        let mut texts = Vec::new();
        for clipped in &frame.shapes {
            collect_text_rects(&clipped.shape, &mut texts);
        }
        let y0 = texts
            .iter()
            .find(|(s, _)| s == "画质")
            .unwrap()
            .1
            .center()
            .y;
        for name in ["画质", "编码", "声音", "扩展"] {
            let r = texts.iter().find(|(s, _)| s == name).unwrap().1;
            assert!(
                (r.center().y - y0).abs() < 1.0,
                "tab {name} wrapped to another row"
            );
        }
        let pos = texts.iter().find(|(s, _)| s == "编码").unwrap().1.center();
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mk = |events: Vec<egui::Event>| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(360.0, 780.0),
            )),
            events,
            ..Default::default()
        };
        run_clean(&ctx, mk(vec![]), |ui| {
            category_bar(ui, &mut cat);
        });
        let press = egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        };
        let release = egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        };
        run_clean(&ctx, mk(vec![press]), |ui| {
            category_bar(ui, &mut cat);
        });
        run_clean(&ctx, mk(vec![release]), |ui| {
            category_bar(ui, &mut cat);
        });
        assert_eq!(cat, Category::Codec);
    }
    #[test]
    fn switch_row_toggles_only_when_enabled() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut value = false;
        let mut texts = Vec::new();
        // Render once to gather positions on this context:
        let mut f = ctx.run_ui(phone_input(), |ui| {
            switch_row(ui, "测试开关", "说明文字", &mut value, true);
        });
        for clipped in &f.shapes {
            collect_text_rects(&clipped.shape, &mut texts);
        }
        f.textures_delta.clear();
        let pos = texts
            .iter()
            .find(|(s, _)| s == "测试开关")
            .unwrap()
            .1
            .center();
        let mk = |events: Vec<egui::Event>| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(360.0, 780.0),
            )),
            events,
            ..Default::default()
        };
        for (pressed, enabled) in [(true, true), (false, true), (true, false), (false, false)] {
            let ev = egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            run_clean(&ctx, mk(vec![ev]), |ui| {
                switch_row(ui, "测试开关", "说明文字", &mut value, enabled);
            });
        }
        assert!(value, "enabled click toggles on, disabled click ignored");
    }
}

#[cfg(test)]
mod page_tests {
    use super::*;
    use egui::{Event, Modifiers, Pos2, Shape};

    #[derive(Default)]
    struct Page {
        height: f32,
        scroll: f32,
        labels: Vec<(String, Pos2)>,
        selected: Vec<egui::Rect>,
    }

    impl Page {
        fn record(&mut self, shape: &Shape) {
            match shape {
                Shape::Vec(shapes) => shapes.iter().for_each(|s| self.record(s)),
                Shape::Text(text) => self.labels.push((
                    text.galley.job.text.clone(),
                    text.pos + text.galley.rect.center().to_vec2(),
                )),
                Shape::Rect(rect) if rect.fill == pal().primary_fill => {
                    self.selected.push(rect.rect)
                }
                _ => {}
            }
        }

        // Presets follow their editor. The FPS 自动 also follows the quality 自动.
        fn center(&self, label: &str) -> Pos2 {
            self.labels
                .iter()
                .rev()
                .find(|(text, _)| text == label)
                .unwrap_or_else(|| panic!("missing {label} in {:?}", self.labels))
                .1
        }

        fn picked(&self, label: &str) -> bool {
            let center = self.center(label);
            self.selected.iter().any(|rect| rect.contains(center))
        }
    }

    fn render(
        ctx: &egui::Context,
        model: &mut Model,
        view: &Context<'_>,
        events: Vec<Event>,
    ) -> Page {
        let mut input = egui::RawInput {
            focused: !events
                .iter()
                .any(|e| matches!(e, Event::WindowFocused(false))),
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(411.0, 891.0),
            )),
            ..Default::default()
        };
        let mut page = Page::default();
        // Paint the settled state after the input has been processed once.
        for pass in 0..2 {
            let mut frame = ctx.run_ui(input.clone(), |ui| {
                egui::CentralPanel::default()
                    .frame(controls::page_frame(ui.available_width()))
                    .show(ui, |ui| {
                        let area = controls::page_scroll("viewing-settings").show(ui, |ui| {
                            let before = ui.cursor().top();
                            body(ui, model, view);
                            page.height = ui.cursor().top() - before;
                        });
                        page.scroll = area.state.offset.y;
                    });
            });
            input.events.clear();
            // A test uploads no textures, and epaint panics on a dropped delta.
            frame.textures_delta.clear();
            if pass == 1 {
                for clipped in &frame.shapes {
                    page.record(&clipped.shape);
                }
            }
        }
        page
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn tap(pos: Pos2) -> Vec<Event> {
        vec![
            Event::PointerMoved(pos),
            button(pos, true),
            button(pos, false),
        ]
    }

    #[test]
    fn custom_rates_show_the_saved_values_and_only_exact_presets_light_up() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let view = Context {
            max_mbps: crate::prefs::MAX_CUSTOM_MBPS,
            effective_fps: Some(60),
            ..Context::default()
        };
        let mut model = Model {
            tier: Tier::Custom,
            mbps: 35,
            fps: 75,
            ..Model::default()
        };
        let saved = model;
        let page = render(&ctx, &mut model, &view, vec![]);
        assert_eq!(model, saved);
        page.center("码率上限 · 35 Mbps");
        page.center("帧率 · 75 FPS");
        page.center("被控端在发 60 FPS");
        for label in [
            "5", "10", "20", "50", "100", "200", "自动", "30", "60", "90", "144",
        ] {
            assert!(!page.picked(label), "unexpected highlight on {label}");
        }

        let page = render(&ctx, &mut model, &view, tap(page.center("20")));
        assert_eq!((model.mbps, model.fps), (20, 75));
        assert!(page.picked("20"));
        let page = render(&ctx, &mut model, &view, tap(page.center("60")));
        assert_eq!(model.fps, 60);
        assert!(page.picked("60"));
        let page = render(&ctx, &mut model, &view, tap(page.center("自动")));
        assert_eq!(model.fps, 0);
        assert!(page.picked("自动"));
        assert!(!page.picked("60"));
        page.center("帧率 · 自动");

        let page = render(&ctx, &mut model, &view, tap(page.center("+")));
        assert_eq!(model.fps, 1);
        let page = render(&ctx, &mut model, &view, tap(page.center("−")));
        assert_eq!(model.fps, 0);
        assert!(page.picked("自动"));
    }

    #[test]
    fn swiping_over_a_rate_scrolls_without_editing() {
        use egui::TouchPhase;
        let touch = |pos, phase| Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(1),
            phase,
            pos,
            force: None,
        };
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let view = Context {
            max_mbps: 42,
            ..Context::default()
        };
        let mut model = Model {
            tier: Tier::Custom,
            mbps: 35,
            fps: FOLLOW_SCREEN_FPS + 1,
            ..Model::default()
        };
        let saved = model;
        // Let egui detect the touchscreen before it registers the scroll area.
        let page = render(
            &ctx,
            &mut model,
            &view,
            vec![
                touch(Pos2::ZERO, TouchPhase::Start),
                touch(Pos2::ZERO, TouchPhase::End),
            ],
        );
        let start = page.center("35 Mbps");
        let end = start - egui::vec2(0.0, 80.0);
        render(
            &ctx,
            &mut model,
            &view,
            vec![
                touch(start, TouchPhase::Start),
                Event::PointerMoved(start),
                button(start, true),
            ],
        );
        render(
            &ctx,
            &mut model,
            &view,
            vec![touch(end, TouchPhase::Move), Event::PointerMoved(end)],
        );
        let page = render(
            &ctx,
            &mut model,
            &view,
            vec![
                touch(end, TouchPhase::End),
                button(end, false),
                Event::PointerGone,
            ],
        );
        assert!(page.scroll > 0.0);
        assert_eq!(model, saved);
        assert!(ctx.memory(|m| m.focused().is_none()));
    }

    #[test]
    fn number_entry_commits_once_and_obeys_each_limit() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let view = Context {
            max_mbps: 42,
            ..Context::default()
        };
        let mut model = Model {
            tier: Tier::Custom,
            mbps: 35,
            fps: 75,
            ..Model::default()
        };
        use crate::native_fields as nf;
        nf::set_lang_en(&ctx, false);

        // Out-of-range inputs keep the draft and report range error; valid input
        // commits once on Done (`request_commit`) and closes the draft.
        let page = render(&ctx, &mut model, &view, vec![]);
        render(&ctx, &mut model, &view, tap(page.center("35 Mbps")));

        let mbps_key = nf::numeric_field_key(" Mbps");
        let fps_key = nf::numeric_field_key(" FPS");

        // Draft open with untouched initial value: model not changed.
        assert_eq!((model.mbps, model.fps), (35, 75));
        nf::simulate_native_change(&ctx, &mbps_key, "0");
        render(&ctx, &mut model, &view, vec![]);
        assert_eq!(
            (model.mbps, model.fps),
            (35, 75),
            "draft before confirmation"
        );
        nf::request_commit(&ctx, &mbps_key);
        render(&ctx, &mut model, &view, vec![]);
        assert_eq!(
            model.mbps, 35,
            "below-min draft is not clamped or committed"
        );
        assert!(
            !nf::field_error(&ctx, &mbps_key).is_empty(),
            "range error shown"
        );
        assert!(
            nf::is_native_draft_open(&ctx, &mbps_key),
            "invalid draft kept open"
        );

        nf::simulate_native_change(&ctx, &mbps_key, "30");
        nf::request_commit(&ctx, &mbps_key);
        let page = render(&ctx, &mut model, &view, vec![]);
        assert_eq!(model.mbps, 30);
        assert!(nf::field_error(&ctx, &mbps_key).is_empty());
        assert!(!nf::is_native_draft_open(&ctx, &mbps_key));

        // Above max (999 over 30..=42) also keeps draft; then valid 42 commits.
        render(&ctx, &mut model, &view, tap(page.center("30 Mbps")));
        nf::simulate_native_change(&ctx, &mbps_key, "999");
        nf::request_commit(&ctx, &mbps_key);
        render(&ctx, &mut model, &view, vec![]);
        assert_eq!(model.mbps, 30);
        assert!(nf::is_native_draft_open(&ctx, &mbps_key));
        nf::simulate_native_change(&ctx, &mbps_key, "42");
        nf::request_commit(&ctx, &mbps_key);
        let page = render(&ctx, &mut model, &view, vec![]);
        assert_eq!(model.mbps, 42);

        // FPS: 999 rejected (max FOLLOW_SCREEN_FPS = 240), 0 valid -> 跟随屏幕.
        render(&ctx, &mut model, &view, tap(page.center("75 FPS")));
        nf::simulate_native_change(&ctx, &fps_key, "999");
        nf::request_commit(&ctx, &fps_key);
        render(&ctx, &mut model, &view, vec![]);
        assert_eq!(model.fps, 75);
        nf::simulate_native_change(&ctx, &fps_key, "0");
        nf::request_commit(&ctx, &fps_key);
        let page = render(&ctx, &mut model, &view, vec![]);
        assert_eq!(model.fps, 0);

        // "跟随屏幕" -> 72 commits 72 FPS.
        render(&ctx, &mut model, &view, tap(page.center("跟随屏幕")));
        nf::simulate_native_change(&ctx, &fps_key, "72");
        nf::request_commit(&ctx, &fps_key);
        let _ = render(&ctx, &mut model, &view, vec![]);
        assert_eq!(model.fps, 72);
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
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let height = render(&ctx, &mut model, &view, vec![]).height;
        // The same page, with a paragraph under each card, came to 1419 pt in
        // the preview: the sentences cost more than the controls they explain.
        // W-13 raised touch minimum height from 46 to 48 dp (+2 pt on each
        // button row, ~+8 pt total on this page); keep a tight 1170 pt budget.
        assert!(
            height <= 1170.0,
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
    #[test]
    fn a_window_focus_change_preserves_the_numeric_draft() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let view = Context {
            max_mbps: 500,
            ..Default::default()
        };
        let mut model = Model {
            fps: 75,
            ..Default::default()
        };
        use crate::native_fields as nf;
        let page = render(&ctx, &mut model, &view, vec![]);
        render(&ctx, &mut model, &view, tap(page.center("75 FPS")));
        let fps_key = nf::numeric_field_key(" FPS");
        nf::simulate_native_change(&ctx, &fps_key, "72");
        render(&ctx, &mut model, &view, vec![]);
        render(&ctx, &mut model, &view, vec![Event::WindowFocused(false)]);
        render(&ctx, &mut model, &view, vec![Event::WindowFocused(true)]);
        assert_eq!(model.fps, 75, "window focus change must not commit draft");
        assert!(nf::is_native_draft_open(&ctx, &fps_key));
        ctx.memory_mut(|memory| {
            if let Some(fid) = memory.focused() {
                memory.surrender_focus(fid);
            }
        });
        render(&ctx, &mut model, &view, vec![]);
        assert_eq!(model.fps, 75, "egui focus loss alone must not commit draft");
        nf::request_commit(&ctx, &fps_key);
        render(&ctx, &mut model, &view, vec![]);
        assert_eq!(model.fps, 72, "explicit commit writes the preserved draft");
    }
}

#[cfg(test)]
mod w13_settings_tests {
    use super::*;
    use crate::metrics::{rects_meet_gap, target_meets_minimum};
    use egui::{Color32, Pos2, Rect, Shape, vec2};

    fn run_two(
        ctx: &egui::Context,
        size: egui::Vec2,
        events: Vec<egui::Event>,
        mut f: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            focused: true,
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| f(ui));
        out.textures_delta.clear();
        out
    }

    fn walk_rects(s: &Shape, v: &mut Vec<Rect>) {
        match s {
            Shape::Vec(items) => {
                for i in items {
                    walk_rects(i, v);
                }
            }
            Shape::Rect(r) if r.fill.a() > 0 => v.push(r.rect),
            _ => {}
        }
    }

    fn height_rects(out: &egui::FullOutput, h: f32) -> Vec<Rect> {
        let mut all = Vec::new();
        for c in &out.shapes {
            walk_rects(&c.shape, &mut all);
        }
        let mut out_r: Vec<Rect> = Vec::new();
        for r in all {
            if (r.height() - h).abs() < 0.05 && !out_r.contains(&r) {
                out_r.push(r);
            }
        }
        out_r
    }

    fn walk_text_colors(s: &Shape, out_t: &mut Vec<(String, Color32, Rect)>) {
        match s {
            Shape::Vec(items) => {
                for i in items {
                    walk_text_colors(i, out_t);
                }
            }
            Shape::Text(t) => {
                let col = t
                    .galley
                    .job
                    .sections
                    .first()
                    .map(|sec| sec.format.color)
                    .unwrap_or(Color32::WHITE);
                out_t.push((
                    t.galley.job.text.clone(),
                    col,
                    Rect::from_min_size(t.pos, t.galley.size()),
                ));
            }
            _ => {}
        }
    }

    fn texts_with_colors(out: &egui::FullOutput) -> Vec<(String, Color32, Rect)> {
        let mut v = Vec::new();
        for c in &out.shapes {
            walk_text_colors(&c.shape, &mut v);
        }
        v
    }

    #[test]
    fn rate_presets_grid_3_or_4_columns_all_48_and_gap_8() {
        for avail in [180.0, 200.0, 260.0, 300.0, 360.0] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let mut value = 60u32;
            let mut out = None;
            for _ in 0..2 {
                let o = run_two(&ctx, vec2(avail, 500.0), vec![], |ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    ui.set_max_width(avail);
                    rate_presets(ui, &mut value, &[0, 30, 60, 90, 144], 144);
                });
                out = Some(o);
            }
            let rects = height_rects(out.as_ref().unwrap(), 48.0);
            assert_eq!(rects.len(), 5, "5 fps presets rendered at width {avail}");
            for r in &rects {
                assert!(
                    target_meets_minimum(r.width(), r.height(), false),
                    "preset {r:?}"
                );
            }
            for i in 0..rects.len() {
                for j in (i + 1)..rects.len() {
                    let a = rects[i];
                    let b = rects[j];
                    assert!(
                        rects_meet_gap(
                            a.left(),
                            a.top(),
                            a.right(),
                            a.bottom(),
                            b.left(),
                            b.top(),
                            b.right(),
                            b.bottom(),
                            8.0
                        ),
                        "preset gap <8: {a:?} vs {b:?} at width {avail}"
                    );
                }
            }
            let min_left = rects.iter().map(|r| r.left()).fold(f32::INFINITY, f32::min);
            let first_row: Vec<&Rect> = rects
                .iter()
                .filter(|r| (r.left() - min_left).abs() < 200.0)
                .collect();
            let _ = first_row;
            // Count items sharing the topmost row.
            let min_top = rects.iter().map(|r| r.top()).fold(f32::INFINITY, f32::min);
            let top_count = rects
                .iter()
                .filter(|r| (r.top() - min_top).abs() < 1.0)
                .count();
            if avail >= 200.0 {
                assert!(
                    (3..=4).contains(&top_count),
                    "3-4 columns expected at {avail}, got {top_count}"
                );
            }
        }
    }

    #[test]
    fn menu_row_disabled_reason_and_selection_guard_and_checkmark() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let pal = pal();
        // Disabled + selected must NOT paint selection fill; detail stays muted.
        let out = run_two(&ctx, vec2(360.0, 200.0), vec![], |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let _ = menu_row(
                ui,
                "不可用选项",
                "不可用原因说明文字",
                Some(true),
                false,
                false,
            );
            let _ = menu_row(ui, "可用选项", "当前值详情", Some(true), true, false);
            let _ = menu_row(ui, "普通禁用行", "禁用原因文字", None, false, false);
        });
        let rows_fills: Vec<(Color32, Rect)> = {
            let mut rects = Vec::new();
            walk_rects_list(&out, &mut rects);
            rects
        };
        // At least enabled selected row paints selection; disabled selected does not add extra selection fills.
        let sel_count = rows_fills
            .iter()
            .filter(|(c, _)| *c == pal.selection)
            .count();
        assert_eq!(
            sel_count, 1,
            "only enabled selected row paints SELECTION fill, got {rows_fills:?}"
        );
        let ts = texts_with_colors(&out);
        for needle in ["不可用原因说明文字", "当前值详情", "禁用原因文字"] {
            let (_, col, _) = ts
                .iter()
                .find(|(t, _, _)| t.contains(needle))
                .unwrap_or_else(|| panic!("missing {needle}: {ts:?}"));
            assert_eq!(
                *col,
                pal.reason_text(),
                "detail {needle} uses muted reason color"
            );
            assert_ne!(*col, pal.disabled);
        }
        // Checkmark stroke uses checkmark_color() (accent_text).
        let mut strokes = Vec::new();
        for c in &out.shapes {
            collect_line_strokes(&c.shape, &mut strokes);
        }
        assert!(
            strokes.iter().any(|s| s.color == pal.checkmark_color()),
            "selected checkmark uses accent_text color"
        );
    }

    fn walk_rects_list(out: &egui::FullOutput, v: &mut Vec<(Color32, Rect)>) {
        fn rec(s: &Shape, v: &mut Vec<(Color32, Rect)>) {
            match s {
                Shape::Vec(items) => {
                    for i in items {
                        rec(i, v);
                    }
                }
                Shape::Rect(r) if r.fill.a() > 0 => v.push((r.fill, r.rect)),
                _ => {}
            }
        }
        for c in &out.shapes {
            rec(&c.shape, v);
        }
    }

    fn collect_line_strokes(s: &Shape, out_s: &mut Vec<Stroke>) {
        match s {
            Shape::Vec(items) => {
                for i in items {
                    collect_line_strokes(i, out_s);
                }
            }
            Shape::LineSegment { stroke, .. } => out_s.push(*stroke),
            _ => {}
        }
    }

    #[test]
    fn switch_row_disabled_hint_muted_and_toggle_queue_emits_on_off() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let pal = pal();
        let mut v_off = false;
        let mut out = None;
        for _ in 0..2 {
            out = Some(run_two(&ctx, vec2(360.0, 200.0), vec![], |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                let _ = switch_row(ui, "禁用开关", "禁用原因说明", &mut v_off, false);
            }));
        }
        let ts = texts_with_colors(out.as_ref().unwrap());
        let (_, col, _) = ts
            .iter()
            .find(|(t, _, _)| t.contains("禁用原因说明"))
            .expect("hint text");
        assert_eq!(*col, pal.reason_text());

        // Enabled switch: tap row center via pointer press/release -> queue [true], then [false].
        let mut val = false;
        let mut center = Pos2::ZERO;
        for _ in 0..2 {
            center = Pos2::ZERO;
            let _ = run_two(&ctx, vec2(360.0, 200.0), vec![], |ui| {
                let r = switch_row(ui, "开关", "", &mut val, true);
                center = r.rect.center();
            });
        }
        assert!(center != Pos2::ZERO);
        let _ = take_switch_toggles(&ctx); // drain any warmup residue
        for expected in [true, false] {
            let _ = run_two(
                &ctx,
                vec2(360.0, 200.0),
                vec![egui::Event::PointerMoved(center)],
                |ui| {
                    let _ = switch_row(ui, "开关", "", &mut val, true);
                },
            );
            let down = egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            };
            let up = egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            };
            let _ = run_two(&ctx, vec2(360.0, 200.0), vec![down], |ui| {
                let _ = switch_row(ui, "开关", "", &mut val, true);
            });
            let _ = run_two(&ctx, vec2(360.0, 200.0), vec![up], |ui| {
                let _ = switch_row(ui, "开关", "", &mut val, true);
            });
            assert_eq!(take_switch_toggles(&ctx), vec![expected]);
            assert_eq!(take_switch_toggles(&ctx), Vec::<bool>::new());
        }
        assert!(!val);
    }

    #[test]
    fn nav_row_narrow_title_and_value_never_overlap() {
        for w in [280.0, 320.0, 360.0] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let out = run_two(&ctx, vec2(w, 200.0), vec![], |ui| {
                let _ = controls::nav_row(
                    ui,
                    Icon::Refresh,
                    "超长的设置项标题名称用来挤压空间",
                    "",
                    "超级长的右侧数值详情文本",
                );
            });
            let ts = texts_with_colors(&out);
            let mut rects: Vec<Rect> = ts.iter().map(|(_, _, r)| *r).collect();
            assert!(rects.len() >= 2, "title and value galleys present");
            let row_right = w - 12.0; // page/child fills width w in root ui? root ui available_width == w
            rects.sort_by(|a, b| a.left().total_cmp(&b.left()));
            let first = rects[0];
            let last = *rects.last().unwrap();
            assert!(
                first.right() <= last.left() + 0.5,
                "nav_row texts overlap at {w}: {rects:?}"
            );
            assert!(
                last.right() <= w + 0.5,
                "nav_row value overflows row at {w}: {rects:?}"
            );
            let _ = row_right;
        }
    }
}
