//! Pure `std + egui` view model and painting for W-12 notice stack and clipboard card.
//!
//! Compiled both in the app and in `tools/ui-preview` via `src/ui/mod.rs`. Never
//! imports crate-root modules (`crate::notices`, JNI, etc.); root `lib.rs` maps
//! `NoticeQueue` entries into [`UiNoticeItem`] and maps events back to actions.

use egui::{Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};

use super::layout::Layout;
use super::theme;

pub const MIN_TOUCH: f32 = 48.0;
pub const GAP: f32 = 8.0;
pub const MAX_VISIBLE: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiNoticeLevel {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiNoticeAction {
    RetryScreen(i32),
    RetryPip(Option<i32>),
    RetryCamera(i32),
    RetryMic,
    RetryMicPermission,
    OpenSettings,
    RetryStorageSettings,
    RetryPullClipboard,
    OpenClipboardCard,
    RetryListRefresh,
    RetryPrefsSave,
    OpenDeviceList,
    Relogin,
    RequestNotifications,
    OpenTransferList,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiNoticeItem {
    pub id: u64,
    pub level: UiNoticeLevel,
    pub text: String,
    pub detail: Option<String>,
    pub expanded: bool,
    pub action: Option<UiNoticeAction>,
    pub action_label: &'static str,
    pub details_label: &'static str,
    pub collapse_label: &'static str,
    pub close_label: &'static str,
    pub level_label: &'static str,
}

impl UiNoticeItem {
    fn has_detail(&self) -> bool {
        self.detail.as_deref().is_some_and(|d| !d.trim().is_empty())
    }

    fn has_buttons(&self) -> bool {
        self.action.is_some() || self.has_detail()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoticeUiEvent {
    Dismiss(u64),
    ToggleDetail(u64),
    RunAction(u64, UiNoticeAction),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClipboardOverlayModel {
    pub capsule: bool,
    pub title: String,
    pub capsule_text: String,
    pub offer_summary: Option<String>,
    pub offer_lines: Vec<String>,
    pub show_progress: bool,
    pub progress_frac: f32,
    pub progress_text: String,
    pub message_text: Option<String>,
    pub error_text: Option<String>,
    pub can_download: bool,
    pub active_download: bool,
    pub download_label: &'static str,
    pub dismiss_offer_label: &'static str,
    pub pull_label: &'static str,
    pub minimize_label: &'static str,
    pub cancel_download_label: &'static str,
    pub close_label: &'static str,
    pub expand_label: &'static str,
    pub hint_text: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardUiEvent {
    DownloadOffer,
    DismissOffer,
    Minimize,
    CancelDownload,
    CloseCard,
    PullRemote,
    ExpandCard,
}

fn viewer_notice_items_id() -> egui::Id {
    egui::Id::new("yonder-w12-viewer-notice-items")
}

fn clipboard_overlay_model_id() -> egui::Id {
    egui::Id::new("yonder-w12-clipboard-overlay-model")
}

pub fn set_notice_overlay_items(ctx: &egui::Context, items: Vec<UiNoticeItem>) {
    ctx.data_mut(|d| d.insert_temp(viewer_notice_items_id(), items));
}

pub fn notice_overlay_items(ctx: &egui::Context) -> Vec<UiNoticeItem> {
    ctx.data(|d| {
        d.get_temp::<Vec<UiNoticeItem>>(viewer_notice_items_id())
            .unwrap_or_default()
    })
}

pub fn set_clipboard_overlay_model(ctx: &egui::Context, model: Option<ClipboardOverlayModel>) {
    ctx.data_mut(|d| d.insert_temp(clipboard_overlay_model_id(), model));
}

pub fn clipboard_overlay_model(ctx: &egui::Context) -> Option<ClipboardOverlayModel> {
    ctx.data(|d| {
        d.get_temp::<Option<ClipboardOverlayModel>>(clipboard_overlay_model_id())
            .flatten()
    })
}

fn level_color(level: UiNoticeLevel) -> Color32 {
    match level {
        UiNoticeLevel::Info => theme::ACCENT_LIGHT,
        UiNoticeLevel::Warning => theme::AMBER,
        UiNoticeLevel::Error => theme::RED,
    }
}

/// Preferred card height from pure section bands. Painting derives every inner
/// rect from the passed `rect`, so hit-test rect and painted rect are identical.
pub fn notice_item_height(item: &UiNoticeItem) -> f32 {
    let mut h = 56.0; // header band (close X is 48 high inside 4..52)
    if item.has_buttons() {
        h += 56.0; // button band (buttons 48 high inside 4..52 of band)
    }
    if item.has_detail() && item.expanded {
        h += 128.0; // detail band (ScrollArea 120 high inside 4..124 of band)
    }
    h
}

/// Deterministically picks non-overlapping rects inside `safe` (clamped to it)
/// avoiding `occupied` by at least `GAP` (8dp). Returns the longest prefix that
/// fits inside `safe` without overlap (capped at `max_count` and `max_total_h`).
pub fn place_overlay_items(
    safe: Rect,
    sizes: &[Vec2],
    max_count: usize,
    max_total_h: f32,
    occupied_seed: &[Rect],
) -> Vec<Rect> {
    if !safe.is_positive() || sizes.is_empty() || max_count == 0 {
        return Vec::new();
    }
    let mut occupied: Vec<Rect> = occupied_seed
        .iter()
        .copied()
        .filter(|r| r.is_positive())
        .map(|r| r.expand(GAP))
        .collect();
    let mut placed: Vec<Rect> = Vec::new();
    let mut used_h = 0.0f32;
    let max_total_h = max_total_h.min(safe.height()).max(1.0);
    for &size in sizes.iter().take(max_count) {
        let w = size.x.min((safe.width() - 8.0).max(1.0)).max(1.0);
        let h = size.y.min((safe.height() - 16.0).max(1.0)).max(1.0);
        if !placed.is_empty() && used_h + GAP + h > max_total_h {
            break;
        }
        let y_bottom_start = safe.bottom() - h - 8.0;
        let mut ys: Vec<f32> = vec![y_bottom_start, safe.top() + 4.0];
        for pr in placed.iter().chain(occupied_seed.iter()) {
            if pr.is_positive() {
                ys.push(pr.top() - GAP - h);
            }
        }
        let mut gy = y_bottom_start;
        loop {
            ys.push(gy);
            if gy - (h + GAP) < safe.top() + 4.0 {
                break;
            }
            gy -= h + GAP;
        }
        ys.sort_by(|a, b| b.total_cmp(a));
        ys.dedup_by(|a, b| (*a - *b).abs() < 0.01);
        let mut candidates: Vec<Pos2> = Vec::new();
        for x in [safe.left() + 8.0, safe.right() - w - 8.0] {
            for &y in &ys {
                candidates.push(pos2(x, y));
            }
        }
        let clamp_rect = |p: Pos2| {
            let cx = p.x.clamp(safe.left(), (safe.right() - w).max(safe.left()));
            let cy = p.y.clamp(safe.top(), (safe.bottom() - h).max(safe.top()));
            Rect::from_min_size(pos2(cx, cy), vec2(w, h))
        };
        // Expand exclusion zones by full GAP: touching expanded edge means exact
        // GAP separation (zero intersection area). Never overlap; return a prefix.
        let chosen = candidates
            .iter()
            .map(|c| clamp_rect(*c))
            .find(|r| occupied.iter().all(|o| rects_have_min_gap(*r, *o, 0.0)));
        let Some(rect) = chosen else {
            break;
        };
        used_h = if placed.is_empty() {
            h
        } else {
            used_h + GAP + h
        };
        occupied.push(rect.expand(GAP));
        placed.push(rect);
    }
    placed
}

/// Pure non-viewer notice rects: bottom-anchored inside `safe` (already inset-aware).
pub fn nonviewer_notice_rects(safe: Rect, items: &[UiNoticeItem]) -> Vec<Rect> {
    let max_w = (safe.width() - 16.0).min(440.0);
    let sizes: Vec<Vec2> = items
        .iter()
        .take(MAX_VISIBLE)
        .map(|it| vec2(max_w, notice_item_height(it)))
        .collect();
    place_overlay_items(safe, &sizes, MAX_VISIBLE, safe.height(), &[])
}

/// Viewer notice rects placed clear of `hud` (bar/rail/sheet/readout/capsules),
/// pad, zoom pill and `extra_avoid` (remote bar/strip rects), never overlapping.
pub fn viewer_notice_rects(
    hud: &Layout,
    pad: Option<Rect>,
    pill: Option<Rect>,
    extra_avoid: &[Rect],
    items: &[UiNoticeItem],
) -> Vec<Rect> {
    let max_w = (hud.safe.width() - 16.0).min(440.0);
    let sizes: Vec<Vec2> = items
        .iter()
        .take(MAX_VISIBLE)
        .map(|it| vec2(max_w, notice_item_height(it)))
        .collect();
    let mut occ: Vec<Rect> = hud.regions().collect();
    occ.extend(pad);
    occ.extend(pill);
    occ.extend(extra_avoid.iter().copied());
    place_overlay_items(
        hud.safe,
        &sizes,
        MAX_VISIBLE,
        hud.safe.height() * 0.56,
        &occ,
    )
}

/// Single clipboard card / capsule rect avoiding HUD regions and other overlays.
pub fn clipboard_overlay_rect(
    hud: &Layout,
    pad: Option<Rect>,
    pill: Option<Rect>,
    extra_avoid: &[Rect],
    model: &ClipboardOverlayModel,
) -> Rect {
    let safe = hud.safe;
    if !safe.is_positive() {
        return Rect::NOTHING;
    }
    if model.capsule {
        let w = (safe.width() - 16.0).min(320.0).max(1.0);
        let mut occ: Vec<Rect> = hud.regions().collect();
        occ.extend(pad);
        occ.extend(pill);
        occ.extend(extra_avoid.iter().copied());
        return place_overlay_items(safe, &[vec2(w, MIN_TOUCH)], 1, MIN_TOUCH, &occ)
            .into_iter()
            .next()
            .unwrap_or(Rect::from_min_size(safe.left_top(), vec2(w, MIN_TOUCH)));
    }
    let w = (safe.width() - 16.0).min(420.0).max(1.0);
    let mut want_h = 56.0 + 60.0 + 32.0; // header + pull row + hint
    if model.offer_summary.is_some() {
        want_h += 40.0 + model.offer_lines.len() as f32 * 20.0 + 64.0;
    }
    if model.show_progress || model.message_text.is_some() {
        want_h += 92.0;
    }
    if model.error_text.is_some() {
        want_h += 44.0;
    }
    if model.active_download {
        want_h += 60.0;
    }
    let max_h = (safe.height() * 0.65)
        .min(440.0)
        .max(160.0)
        .min(safe.height());
    let h = want_h.min(max_h);
    let mut occ: Vec<Rect> = hud.regions().collect();
    occ.extend(pad);
    occ.extend(pill);
    occ.extend(extra_avoid.iter().copied());
    place_overlay_items(safe, &[vec2(w, h)], 1, h + 1.0, &occ)
        .into_iter()
        .next()
        .unwrap_or(Rect::from_min_size(safe.left_top(), vec2(w, h)))
}

fn paint_button_at(ui: &egui::Ui, id: egui::Id, rect: Rect, label: &str, enabled: bool) -> bool {
    let response = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label.to_owned())
    });
    if ui.is_rect_visible(rect) {
        let fill = if !enabled {
            theme::SURFACE
        } else if response.is_pointer_button_down_on() {
            theme::ACTIVE
        } else if response.hovered() {
            theme::HOVER
        } else {
            theme::HOVER.gamma_multiply(0.85)
        };
        let p = ui.painter();
        p.rect_filled(rect, 8.0, fill);
        p.rect_stroke(rect, 8.0, Stroke::new(1.0, theme::LINE), StrokeKind::Inside);
        let fg = if enabled { theme::TEXT } else { theme::MUTED };
        let galley = p.layout(
            label.to_owned(),
            FontId::proportional(theme::SMALL),
            fg,
            (rect.width() - 12.0).max(8.0),
        );
        p.galley(
            pos2(
                rect.center().x - galley.size().x * 0.5,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            fg,
        );
    }
    enabled && response.clicked()
}

fn paint_close_x(ui: &egui::Ui, id: egui::Id, rect: Rect, label: &str) -> bool {
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label.to_owned())
    });
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        if response.hovered() || response.is_pointer_button_down_on() {
            p.rect_filled(rect, 8.0, theme::HOVER);
        }
        let inner = rect.shrink(15.0);
        let stroke = Stroke::new(2.0, theme::TEXT);
        p.line_segment([inner.left_top(), inner.right_bottom()], stroke);
        p.line_segment([inner.left_bottom(), inner.right_top()], stroke);
    }
    response.clicked()
}

/// Paints one notice card strictly inside `rect` (direct painter + `ui.interact`).
pub fn paint_notice_card(ui: &mut egui::Ui, rect: Rect, item: &UiNoticeItem) -> Vec<NoticeUiEvent> {
    let mut events = Vec::new();
    if !rect.is_positive() {
        return events;
    }
    let p = ui.painter().with_clip_rect(rect);
    let accent = level_color(item.level);
    p.rect_filled(rect, 10.0, theme::SURFACE);
    p.rect_filled(
        Rect::from_min_max(rect.left_top(), pos2(rect.left() + 4.0, rect.bottom())),
        2.0,
        accent,
    );
    p.rect_stroke(
        rect,
        10.0,
        Stroke::new(1.0, theme::LINE),
        StrokeKind::Inside,
    );

    let x_rect = Rect::from_min_size(
        pos2(rect.right() - MIN_TOUCH - 4.0, rect.top() + 4.0),
        vec2(MIN_TOUCH, MIN_TOUCH),
    );
    if paint_close_x(
        ui,
        ui.id().with(("w12-notice-close", item.id)),
        x_rect,
        item.close_label,
    ) {
        events.push(NoticeUiEvent::Dismiss(item.id));
    }

    // Main text: colored level label prefix + TEXT main sentence (never raw detail).
    let text_rect = Rect::from_min_max(
        pos2(rect.left() + 12.0, rect.top() + 4.0),
        pos2(x_rect.left() - 8.0, rect.top() + 52.0),
    );
    let mut job = egui::text::LayoutJob::default();
    job.append(
        item.level_label,
        0.0,
        egui::TextFormat {
            font_id: FontId::proportional(theme::SMALL),
            color: accent,
            ..Default::default()
        },
    );
    job.append(
        &format!(" · {}", item.text),
        0.0,
        egui::TextFormat {
            font_id: FontId::proportional(theme::SMALL),
            color: theme::TEXT,
            ..Default::default()
        },
    );
    job.wrap.max_width = text_rect.width().max(16.0);
    let galley = p.layout_job(job);
    p.galley(text_rect.left_top(), galley, theme::TEXT);

    if item.has_buttons() {
        let band_top = rect.top() + 56.0;
        let mut bx = rect.left() + 12.0;
        let bw_max = (rect.right() - 12.0 - bx).max(0.0);
        if item.has_detail() && bw_max >= 48.0 {
            let dw = 92.0f32.min(bw_max);
            let drect = Rect::from_min_size(pos2(bx, band_top + 4.0), vec2(dw, MIN_TOUCH));
            let label = if item.expanded {
                item.collapse_label
            } else {
                item.details_label
            };
            if paint_button_at(
                ui,
                ui.id().with(("w12-notice-detail", item.id)),
                drect,
                label,
                true,
            ) {
                events.push(NoticeUiEvent::ToggleDetail(item.id));
            }
            bx += dw + GAP;
        }
        if let Some(action) = item.action {
            let remaining = (rect.right() - 12.0 - bx).max(0.0);
            if remaining >= 48.0 {
                let label_w = ui
                    .painter()
                    .layout_no_wrap(
                        item.action_label.to_owned(),
                        FontId::proportional(theme::SMALL),
                        theme::TEXT,
                    )
                    .size()
                    .x;
                let aw = (label_w + 32.0)
                    .clamp(88.0, remaining.max(88.0))
                    .min(remaining);
                let arect = Rect::from_min_size(pos2(bx, band_top + 4.0), vec2(aw, MIN_TOUCH));
                if paint_button_at(
                    ui,
                    ui.id().with(("w12-notice-action", item.id)),
                    arect,
                    item.action_label,
                    true,
                ) {
                    events.push(NoticeUiEvent::RunAction(item.id, action));
                }
            }
        }
    }

    if item.has_detail() && item.expanded {
        let band_top = rect.top() + 56.0 + 56.0;
        let detail_rect = Rect::from_min_max(
            pos2(rect.left() + 12.0, band_top + 4.0),
            pos2(rect.right() - 12.0, rect.bottom() - 4.0),
        );
        if detail_rect.height() >= 24.0 {
            let detail_id = egui::Id::new(("w12-notice-detail-scroll", item.id));
            ui.scope_builder(
                egui::UiBuilder::new()
                    .id_salt(detail_id)
                    .max_rect(detail_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
                |ui| {
                    ui.shrink_clip_rect(detail_rect);
                    ui.set_width(detail_rect.width());
                    egui::ScrollArea::vertical()
                        .id_salt(detail_id.with("sa"))
                        .max_height(detail_rect.height())
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(item.detail.as_deref().unwrap_or_default())
                                        .size(theme::TINY)
                                        .color(theme::TEXT),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        });
                },
            );
        }
    }
    events
}

/// Paints clipboard card (Expanded) or bottom progress pill (Capsule) inside `rect`.
pub fn paint_clipboard_overlay(
    ui: &mut egui::Ui,
    rect: Rect,
    model: &ClipboardOverlayModel,
) -> Vec<ClipboardUiEvent> {
    let mut events = Vec::new();
    if !rect.is_positive() {
        return events;
    }
    let p = ui.painter().with_clip_rect(rect);
    p.rect_filled(rect, 10.0, theme::SURFACE);
    p.rect_stroke(
        rect,
        10.0,
        Stroke::new(1.0, theme::LINE),
        StrokeKind::Inside,
    );

    let close_rect = Rect::from_min_size(
        pos2(rect.right() - MIN_TOUCH - 4.0, rect.top() + 4.0),
        vec2(MIN_TOUCH, MIN_TOUCH),
    );

    if model.capsule {
        // Bottom progress capsule: click body expands, click X closes view.
        let body_rect = Rect::from_min_max(rect.left_top(), pos2(close_rect.left(), rect.bottom()));
        let resp = ui.interact(
            body_rect,
            ui.id().with("w12-clip-capsule-body"),
            Sense::click(),
        );
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                model.expand_label.to_owned(),
            )
        });
        if ui.is_rect_visible(rect) {
            if resp.hovered() {
                p.rect_filled(rect.shrink(1.0), 10.0, theme::HOVER);
            }
            let frac = model.progress_frac.clamp(0.0, 1.0);
            if model.active_download && frac > 0.0 {
                let bar = Rect::from_min_max(
                    pos2(rect.left() + 8.0, rect.bottom() - 5.0),
                    pos2(
                        (rect.left() + 8.0 + (rect.width() - 16.0) * frac).min(rect.right() - 8.0),
                        rect.bottom() - 3.0,
                    ),
                );
                p.rect_filled(bar, 1.0, theme::ACCENT);
            }
            let text_rect = Rect::from_min_max(
                pos2(rect.left() + 12.0, rect.top()),
                pos2(close_rect.left() - 4.0, rect.bottom()),
            );
            let galley = p.layout(
                model.capsule_text.clone(),
                FontId::proportional(theme::SMALL),
                theme::TEXT,
                text_rect.width().max(16.0),
            );
            p.galley(
                pos2(
                    text_rect.left(),
                    (text_rect.center().y - galley.size().y * 0.5).max(rect.top() + 2.0),
                ),
                galley,
                theme::TEXT,
            );
        }
        if paint_close_x(
            ui,
            ui.id().with("w12-clip-capsule-x"),
            close_rect,
            model.close_label,
        ) {
            events.push(ClipboardUiEvent::CloseCard);
        } else if resp.clicked() {
            events.push(ClipboardUiEvent::ExpandCard);
        }
        return events;
    }

    // Expanded header outside ScrollArea: title never leaves the top of the card.
    let title_rect = Rect::from_min_max(
        pos2(rect.left() + 12.0, rect.top() + 4.0),
        pos2(close_rect.left() - 8.0, rect.top() + 52.0),
    );
    let title_galley = p.layout_no_wrap(
        model.title.clone(),
        FontId::proportional(theme::SECTION),
        theme::TEXT,
    );
    p.galley(
        title_rect.left_center() - vec2(0.0, title_galley.size().y * 0.5),
        title_galley,
        theme::TEXT,
    );
    if paint_close_x(
        ui,
        ui.id().with("w12-clip-card-x"),
        close_rect,
        model.close_label,
    ) {
        events.push(ClipboardUiEvent::CloseCard);
    }

    let body_rect = Rect::from_min_max(
        pos2(rect.left() + 12.0, rect.top() + 56.0),
        pos2(rect.right() - 12.0, rect.bottom() - 8.0),
    );
    if body_rect.height() < 48.0 {
        return events;
    }
    ui.scope_builder(
        egui::UiBuilder::new()
            .id_salt("w12-clip-card-body")
            .max_rect(body_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
        |ui| {
            ui.shrink_clip_rect(body_rect);
            ui.set_width(body_rect.width());
            ui.spacing_mut().item_spacing = vec2(GAP, GAP);
            egui::ScrollArea::vertical()
                .id_salt("w12-clip-card-scroll")
                .max_height(body_rect.height())
                .show(ui, |ui| {
                    ui.set_width(ui.available_width().min(body_rect.width()));
                    let button_row = |ui: &mut egui::Ui, f: &mut dyn FnMut(&mut egui::Ui)| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = GAP;
                            f(ui);
                        });
                    };
                    if let Some(summary) = &model.offer_summary {
                        ui.add(egui::Label::new(RichText::new(summary).color(theme::TEXT)).wrap());
                        for line in &model.offer_lines {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(line).size(theme::TINY).color(theme::MUTED),
                                )
                                .wrap(),
                            );
                        }
                        button_row(ui, &mut |ui| {
                            let bw = ((ui.available_width() - GAP) * 0.5).max(48.0);
                            if ui
                                .add_sized(
                                    [bw, MIN_TOUCH],
                                    egui::Button::new(model.download_label).fill(theme::HOVER),
                                )
                                .clicked()
                            {
                                events.push(ClipboardUiEvent::DownloadOffer);
                            }
                            let bw2 = (ui.available_width()).max(48.0);
                            if ui
                                .add_sized(
                                    [bw2, MIN_TOUCH],
                                    egui::Button::new(model.dismiss_offer_label).fill(theme::HOVER),
                                )
                                .clicked()
                            {
                                events.push(ClipboardUiEvent::DismissOffer);
                            }
                        });
                    }
                    if model.show_progress {
                        ui.add(
                            egui::ProgressBar::new(model.progress_frac.clamp(0.0, 1.0))
                                .show_percentage(),
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(&model.progress_text).color(theme::TEXT),
                            )
                            .wrap(),
                        );
                    } else if let Some(msg) = &model.message_text {
                        ui.add(egui::Label::new(RichText::new(msg).color(theme::TEXT)).wrap());
                    }
                    if let Some(err) = &model.error_text {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{}: {err}", model.title)).color(theme::RED),
                            )
                            .wrap(),
                        );
                    }
                    if model.active_download {
                        button_row(ui, &mut |ui| {
                            let bw = ((ui.available_width() - GAP) * 0.5).max(48.0);
                            if ui
                                .add_sized(
                                    [bw, MIN_TOUCH],
                                    egui::Button::new(model.minimize_label).fill(theme::HOVER),
                                )
                                .clicked()
                            {
                                events.push(ClipboardUiEvent::Minimize);
                            }
                            let bw2 = (ui.available_width()).max(48.0);
                            if ui
                                .add_sized(
                                    [bw2, MIN_TOUCH],
                                    egui::Button::new(model.cancel_download_label)
                                        .fill(theme::HOVER),
                                )
                                .clicked()
                            {
                                events.push(ClipboardUiEvent::CancelDownload);
                            }
                        });
                    } else if model.offer_summary.is_some() {
                        button_row(ui, &mut |ui| {
                            if ui
                                .add_sized(
                                    [ui.available_width().max(48.0), MIN_TOUCH],
                                    egui::Button::new(model.minimize_label).fill(theme::HOVER),
                                )
                                .clicked()
                            {
                                events.push(ClipboardUiEvent::Minimize);
                            }
                        });
                    }
                    button_row(ui, &mut |ui| {
                        if ui
                            .add_sized(
                                [ui.available_width().max(48.0), MIN_TOUCH],
                                egui::Button::new(model.pull_label).fill(theme::HOVER),
                            )
                            .clicked()
                        {
                            events.push(ClipboardUiEvent::PullRemote);
                        }
                    });
                    ui.add(
                        egui::Label::new(
                            RichText::new(model.hint_text)
                                .size(theme::TINY)
                                .color(theme::MUTED),
                        )
                        .wrap(),
                    );
                });
        },
    );
    events
}

/// Pure overlap helper for tests and placement invariants.
pub fn rects_have_min_gap(a: Rect, b: Rect, min_gap: f32) -> bool {
    if a.area() <= 0.0 || b.area() <= 0.0 {
        return true;
    }
    a.intersect(b).area() <= 0.0 && {
        let h_sep = b.left() - a.right() >= min_gap || a.left() - b.right() >= min_gap;
        let v_sep = b.top() - a.bottom() >= min_gap || a.top() - b.bottom() >= min_gap;
        h_sep || v_sep
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u64, expanded: bool, with_detail: bool) -> UiNoticeItem {
        UiNoticeItem {
            id,
            level: UiNoticeLevel::Warning,
            text: format!("Notice {id} message").repeat(3),
            detail: if with_detail {
                Some(format!("detail chain {id}\nline2"))
            } else {
                None
            },
            expanded,
            action: Some(UiNoticeAction::RetryListRefresh),
            action_label: "Retry",
            details_label: "Details",
            collapse_label: "Collapse",
            close_label: "Close",
            level_label: "Warning",
        }
    }

    #[test]
    fn nonviewer_notice_rects_stay_in_safe_and_clear_at_multiple_sizes() {
        let items = vec![
            item(1, true, true),
            item(2, false, true),
            item(3, false, false),
        ];
        for (w, h, top_inset, bottom_inset) in [
            (320.0, 640.0, 24.0, 24.0),
            (360.0, 640.0, 28.0, 16.0),
            (411.0, 891.0, 32.0, 24.0),
            (640.0, 360.0, 24.0, 16.0),
            (891.0, 411.0, 24.0, 24.0),
        ] {
            let safe = Rect::from_min_max(pos2(8.0, top_inset), pos2(w - 8.0, h - bottom_inset));
            let rects = nonviewer_notice_rects(safe, &items);
            assert!(!rects.is_empty(), "at least one notice visible on {w}x{h}");
            assert!(rects.len() <= MAX_VISIBLE, "{w}x{h}");
            if h - top_inset - bottom_inset >= 580.0 {
                assert_eq!(
                    rects.len(),
                    MAX_VISIBLE,
                    "tall portrait shows all 3 on {w}x{h}"
                );
            }
            for r in &rects {
                assert!(safe.contains_rect(*r), "{r:?} outside {safe:?}");
            }
            for i in 0..rects.len() {
                for j in (i + 1)..rects.len() {
                    assert!(
                        rects_have_min_gap(rects[i], rects[j], GAP),
                        "{w}x{h}: {:?} too close to {:?}",
                        rects[i],
                        rects[j]
                    );
                }
            }
        }
    }

    #[test]
    fn notice_card_buttons_emit_exact_events_and_48_slots() {
        assert_eq!(MIN_TOUCH, 48.0);
        assert!(GAP >= 8.0);
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let it = item(7, false, true);
        assert_eq!(notice_item_height(&it), 56.0 + 56.0);
        assert_eq!(
            notice_item_height(&item(7, true, true)),
            56.0 + 56.0 + 128.0
        );
        let rect = Rect::from_min_size(pos2(10.0, 20.0), vec2(360.0, notice_item_height(&it)));
        let run = |events: Vec<egui::Event>, out: &mut Vec<NoticeUiEvent>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut full = ctx.run_ui(input, |ui| {
                *out = paint_notice_card(ui, rect, &it);
            });
            full.textures_delta.clear();
        };
        let mut evs = Vec::new();
        let close_c = pos2(rect.right() - MIN_TOUCH * 0.5 - 4.0, rect.top() + 28.0);
        let detail_c = pos2(rect.left() + 12.0 + 46.0, rect.top() + 56.0 + 28.0);
        let action_c = pos2(
            rect.left() + 12.0 + 92.0 + GAP + 50.0,
            rect.top() + 56.0 + 28.0,
        );
        for (pt, expected) in [
            (close_c, NoticeUiEvent::Dismiss(7)),
            (detail_c, NoticeUiEvent::ToggleDetail(7)),
            (
                action_c,
                NoticeUiEvent::RunAction(7, UiNoticeAction::RetryListRefresh),
            ),
        ] {
            evs.clear();
            let button = |pressed| egui::Event::PointerButton {
                pos: pt,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            run(vec![], &mut evs);
            run(vec![egui::Event::PointerMoved(pt), button(true)], &mut evs);
            run(vec![button(false), egui::Event::PointerGone], &mut evs);
            assert!(evs.contains(&expected), "at {pt:?} got {evs:?}");
        }
    }

    #[test]
    fn clipboard_capsule_and_card_rects_and_events() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut hud = Layout::new(crate::ui::layout::Input {
            area: Rect::from_min_size(Pos2::ZERO, vec2(411.0, 891.0)),
            size: vec2(1920.0, 1080.0),
            chrome: true,
            tools: 4,
            sheet: None,
            sheet_height: 300.0,
        });
        let model = ClipboardOverlayModel {
            capsule: true,
            title: "剪贴板".into(),
            capsule_text: "正在下载 45%".into(),
            offer_summary: Some("3 files".into()),
            offer_lines: vec!["a.zip".into()],
            show_progress: true,
            progress_frac: 0.45,
            progress_text: "45%".into(),
            message_text: None,
            error_text: None,
            can_download: false,
            active_download: true,
            download_label: "下载",
            dismiss_offer_label: "忽略",
            pull_label: "拉取",
            minimize_label: "最小化",
            cancel_download_label: "取消下载",
            close_label: "关闭",
            expand_label: "展开详情",
            hint_text: "最小化后继续下载",
        };
        let cap_rect = clipboard_overlay_rect(&hud, None, None, &[], &model);
        assert!(cap_rect.height() >= MIN_TOUCH - 0.01);
        assert!(
            !hud.covers(cap_rect),
            "capsule placed clear of HUD chrome regions"
        );
        hud.add_capsule(cap_rect);
        assert!(
            hud.regions().any(|r| r == cap_rect),
            "registered in regions after add_capsule"
        );
        assert!(
            hud.contains(cap_rect.center()),
            "registered via regions when added"
        );

        let mut card_model = model.clone();
        card_model.capsule = false;
        let card_rect = clipboard_overlay_rect(&hud, None, None, &[], &card_model);
        assert!(card_rect.height() <= hud.safe.height() * 0.65 + 1.0);
        assert!(card_rect.bottom() <= hud.safe.bottom());

        // Clicking capsule body emits ExpandCard; clicking X emits CloseCard.
        let run_capsule = |events: Vec<egui::Event>, events_out: &mut Vec<ClipboardUiEvent>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(411.0, 891.0))),
                events,
                ..Default::default()
            };
            let mut full = ctx.run_ui(input, |ui| {
                *events_out = paint_clipboard_overlay(ui, cap_rect, &model);
            });
            full.textures_delta.clear();
        };
        let mut out = Vec::new();
        let body_pt = pos2(cap_rect.left() + 40.0, cap_rect.center().y);
        let btn = |pos: Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run_capsule(vec![], &mut out);
        run_capsule(
            vec![egui::Event::PointerMoved(body_pt), btn(body_pt, true)],
            &mut out,
        );
        run_capsule(
            vec![btn(body_pt, false), egui::Event::PointerGone],
            &mut out,
        );
        assert_eq!(out, vec![ClipboardUiEvent::ExpandCard]);

        out.clear();
        let x_pt = cap_rect.right_center() - vec2(28.0, 0.0);
        run_capsule(
            vec![egui::Event::PointerMoved(x_pt), btn(x_pt, true)],
            &mut out,
        );
        run_capsule(vec![btn(x_pt, false), egui::Event::PointerGone], &mut out);
        assert_eq!(out, vec![ClipboardUiEvent::CloseCard]);
    }
}
