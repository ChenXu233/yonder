//! Display topology, display settings and camera parameter UI (owned by display workstream).
//!
//! Pure egui pages shared with `pages.rs`. Every function reads live state from
//! `StreamControlHandle` / `handle.cameras()` and returns an action enum instead
//! of mutating transport state itself, so the caller owns screen switching and
//! async work (`handle.open_camera`).

use crate::ui::theme::pal;
use eframe::egui;
use egui::{RichText, vec2};
use farwing_client_core::features::stream_control::camera::{CameraControlKind, CameraInfo};
use farwing_client_core::features::stream_control::controller::handle::{
    DisplayChangeRequest, DisplayResolution, DisplayTopologyAction, RemoteScreen,
    StreamControlHandle, StreamControlSnapshot,
};
use farwing_client_core::features::stream_control::wire::DisplayKind;
use farwing_client_core::i18n::t;
use farwing_client_core::media::camera::{Control, Mode, Params};

use crate::display_tools::{
    DisplayRequestPlan, dpi_choices, dpi_label, plan_display_request, resolution_choices,
    screen_title,
};
use crate::ui::{controls, icons::Icon, theme};

/// Local draft/selection state shared by the display and camera pages.
#[derive(Clone, Debug)]
pub struct DisplayUiState {
    /// `-1` auto-selects the active or first non-camera screen.
    pub selected_screen: i32,
    pub resolution_index: usize,
    pub dpi_index: usize,
    pub custom_width: u32,
    pub custom_height: u32,
    pub custom_dpi: u32,
    /// `-1` means no camera chosen yet (first reported camera is used).
    pub camera_id: i32,
    /// Last local error / notice shown on the display settings page.
    pub notice: String,
    /// Explicitly chosen resolution (`None` = keep current resolution).
    pub resolution_choice: Option<DisplayResolution>,
    /// Explicitly chosen DPI percentage (initialized from `current_dpi`).
    pub dpi_choice: Option<u32>,
    /// First tap of virtual-screen removal stores its id for two-tap confirm.
    pub confirm_remove_screen: Option<i32>,
}

impl Default for DisplayUiState {
    fn default() -> Self {
        Self {
            selected_screen: -1,
            resolution_index: 0,
            dpi_index: 0,
            custom_width: 1920,
            custom_height: 1080,
            custom_dpi: 100,
            camera_id: -1,
            notice: String::new(),
            resolution_choice: None,
            dpi_choice: None,
            confirm_remove_screen: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ScreenPickerAction {
    WatchScreen { screen_id: i32, pip: bool },
    OpenCamera { camera_id: i32 },
    StopScreen(i32),
    TogglePipScreen(i32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum DisplaySettingsAction {
    Apply {
        screen_id: i32,
        request: DisplayChangeRequest,
    },
    ApplyTopology {
        origin: i32,
        action: DisplayTopologyAction,
    },
    CancelChange {
        screen_id: i32,
    },
    DismissTopology,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CameraAction {
    Open(i32),
    SetParams {
        id: i32,
        params: Option<Params>,
    },
    Adjust {
        id: i32,
        control: Control,
        value: i32,
        auto: bool,
    },
}

// -- small local touch controls (all >= 46 pt tall) -------------------------

fn choice_cell(
    ui: &mut egui::Ui,
    width: f32,
    label: &str,
    picked: bool,
    enabled: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        vec2(width.max(48.0), theme::CONTROL_HEIGHT.max(48.0)),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let active = enabled && ui.is_enabled();
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, active, picked, label)
    });
    if ui.is_rect_visible(rect) {
        let fill = if picked && active {
            pal().primary_fill
        } else if active && (response.hovered() || response.is_pointer_button_down_on()) {
            pal().hover
        } else {
            pal().surface
        };
        ui.painter().rect_filled(rect, theme::CONTROL_RADIUS, fill);
        ui.painter().rect_stroke(
            rect,
            theme::CONTROL_RADIUS,
            egui::Stroke::new(
                1.0,
                if picked && active {
                    pal().border_focus
                } else {
                    pal().line
                },
            ),
            egui::StrokeKind::Inside,
        );
        let color = if !active {
            pal().disabled
        } else if picked {
            egui::Color32::WHITE
        } else {
            pal().text
        };
        let mut job = egui::text::LayoutJob::simple_singleline(
            label.to_owned(),
            egui::FontId::proportional(theme::SMALL),
            color,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - 12.0).max(8.0));
        let galley = ui.painter().layout_job(job);
        let x = (rect.center().x - galley.size().x / 2.0).max(rect.left() + 6.0);
        ui.painter().galley(
            egui::pos2(x, rect.center().y - galley.size().y / 2.0),
            galley,
            color,
        );
    }
    response
}

/// Two-column row-major grid; values are compared with `PartialEq`, never
/// matched by fragile indices.
fn choice_grid<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    options: &[(T, String, bool)],
    selected: Option<T>,
) -> Option<usize> {
    let mut tapped = None;
    let gap = ui.spacing().item_spacing.x.max(8.0);
    let vgap = ui.spacing().item_spacing.y.max(8.0);
    ui.spacing_mut().item_spacing.y = vgap;
    let width = crate::metrics::cell_width(ui.available_width(), 2, gap)
        .floor()
        .max(48.0);
    for (row_idx, row) in options.chunks(2).enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (col_idx, (value, label, enabled)) in row.iter().enumerate() {
                let idx = row_idx * 2 + col_idx;
                let picked = selected.is_some_and(|s| s == *value);
                if choice_cell(ui, width, label, picked, *enabled).clicked() && *enabled {
                    tapped = Some(idx);
                }
            }
        });
    }
    tapped
}

fn tap_button(
    ui: &mut egui::Ui,
    width: f32,
    label: &str,
    enabled: bool,
    primary: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        vec2(width.max(48.0), theme::CONTROL_HEIGHT.max(48.0)),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let active = enabled && ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, active, label));
    if ui.is_rect_visible(rect) {
        let fill = if !active {
            pal().sidebar
        } else if primary {
            pal().primary_fill
        } else if response.is_pointer_button_down_on() || response.hovered() {
            pal().hover
        } else {
            pal().surface
        };
        ui.painter().rect_filled(rect, theme::CONTROL_RADIUS, fill);
        ui.painter().rect_stroke(
            rect,
            theme::CONTROL_RADIUS,
            egui::Stroke::new(
                1.0,
                if primary && active {
                    pal().border_focus
                } else {
                    pal().line
                },
            ),
            egui::StrokeKind::Inside,
        );
        let color = if !active {
            pal().disabled
        } else if primary {
            egui::Color32::WHITE
        } else {
            pal().text
        };
        let mut job = egui::text::LayoutJob::simple_singleline(
            label.to_owned(),
            egui::FontId::proportional(theme::SMALL),
            color,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - 12.0).max(8.0));
        let galley = ui.painter().layout_job(job);
        ui.painter().with_clip_rect(rect).galley(
            rect.center() - galley.size() / 2.0,
            galley,
            color,
        );
    }
    response
}

/// Row of up to three equal-width buttons. Items are `(label, enabled, primary)`.
fn button_strip(ui: &mut egui::Ui, items: &[(String, bool, bool)]) -> Option<usize> {
    let mut hit = None;
    let gap = ui.spacing().item_spacing.x.max(8.0);
    let vgap = ui.spacing().item_spacing.y.max(8.0);
    ui.spacing_mut().item_spacing.y = vgap;
    for (row_idx, row) in items.chunks(3).enumerate() {
        let avail = ui.available_width();
        let w = crate::metrics::cell_width(avail, row.len().max(1), gap)
            .floor()
            .max(48.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (col_idx, (label, enabled, primary)) in row.iter().enumerate() {
                let idx = row_idx * 3 + col_idx;
                if tap_button(ui, w, label, *enabled, *primary).clicked() {
                    hit = Some(idx);
                }
            }
        });
    }
    hit
}

fn muted_label(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(theme::SMALL).color(pal().muted)).wrap());
}

fn kind_label(kind: DisplayKind) -> &'static str {
    match kind {
        DisplayKind::Physical => {
            crate::i18n::settings::display_t(crate::i18n::lang()).kind_physical
        }
        DisplayKind::Virtual => crate::i18n::settings::display_t(crate::i18n::lang()).kind_virtual,
        DisplayKind::Exclusive => {
            crate::i18n::settings::display_t(crate::i18n::lang()).kind_exclusive
        }
        DisplayKind::Fallback => {
            crate::i18n::settings::display_t(crate::i18n::lang()).kind_fallback
        }
        DisplayKind::Foreign => crate::i18n::settings::display_t(crate::i18n::lang()).kind_foreign,
        DisplayKind::Camera => crate::i18n::settings::display_t(crate::i18n::lang()).kind_camera,
    }
}

fn non_camera_screens(snapshot: &StreamControlSnapshot) -> Vec<&RemoteScreen> {
    snapshot
        .screens
        .iter()
        .filter(|s| !s.display.is_camera())
        .collect()
}

fn camera_name(info: &CameraInfo) -> String {
    if info.name.trim().is_empty() {
        crate::i18n::settings::fmt_default_camera_name(crate::i18n::lang(), info.id)
    } else {
        info.name.clone()
    }
}

fn short_screen_label(screen: &RemoteScreen) -> String {
    let base = if screen.name.trim().is_empty() {
        format!("{} {}", kind_label(screen.display.kind), screen.id)
    } else {
        screen.name.trim().to_owned()
    };
    if screen.primary {
        crate::i18n::settings::fmt_primary_short_label(crate::i18n::lang(), &(base))
    } else {
        base
    }
}

fn control_label(control: Control) -> &'static str {
    let text = &t().camera;
    match control {
        Control::Brightness => text.brightness,
        Control::Contrast => text.contrast,
        Control::Hue => text.hue,
        Control::Saturation => text.saturation,
        Control::Sharpness => text.sharpness,
        Control::Gamma => text.gamma,
        Control::WhiteBalance => text.white_balance,
        Control::BacklightCompensation => text.backlight,
        Control::Gain => text.gain,
        Control::PowerLineFrequency => text.anti_flicker,
        Control::Exposure => text.exposure,
        Control::Focus => text.focus,
        Control::Zoom => text.zoom,
    }
}

// -- screen picker ---------------------------------------------------------

/// Screen and camera picker.
///
/// - Non-camera `snapshot.screens` rows emit `WatchScreen` (`观看`/`小窗`) and
///   `TogglePipScreen` (`关小窗` on the current PiP screen).
/// - `handle.cameras()` is preferred for `摄像头` rows; when it is empty we
///   fall back to `screens` entries with `is_camera()` (never duplicating), and
///   only when both are empty show `被控端未报告摄像头`.
pub fn show_screen_picker(
    ui: &mut egui::Ui,
    handle: &StreamControlHandle,
    _state: &mut DisplayUiState,
    current_screen: Option<i32>,
    pip_screen: Option<i32>,
) -> Option<ScreenPickerAction> {
    let snapshot = handle.snapshot();
    let current = current_screen.or_else(|| snapshot.remote_display.map(|r| r.screen_id));
    let mut action = None;

    let screens = non_camera_screens(&snapshot);
    controls::section(
        ui,
        crate::i18n::settings::display_t(crate::i18n::lang()).screens_section,
        if snapshot.topology.pending && !snapshot.topology.dismissed {
            crate::i18n::settings::display_t(crate::i18n::lang()).switching
        } else {
            ""
        },
        |ui| {
            if screens.is_empty() {
                muted_label(
                    ui,
                    crate::i18n::settings::display_t(crate::i18n::lang()).no_screens_reported,
                );
            }
            for screen in &screens {
                let is_current = current == Some(screen.id);
                let is_pip = pip_screen == Some(screen.id);
                let blocked = snapshot.topology.blocks(screen.id);
                let enabled = !blocked;
                egui::Frame::new()
                    .fill(if is_current {
                        pal().selection
                    } else {
                        pal().sidebar
                    })
                    .stroke(egui::Stroke::new(
                        1.0,
                        if is_current {
                            pal().border_focus
                        } else {
                            pal().line
                        },
                    ))
                    .corner_radius(theme::CONTROL_RADIUS)
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().interact_size.y = 0.0;
                            ui.add(
                                egui::Label::new(
                                    RichText::new(screen_title(screen))
                                        .size(theme::BODY)
                                        .strong()
                                        .family(crate::ui::theme::bold_family_for(ui.ctx()))
                                        .color(if is_current {
                                            pal().accent_light
                                        } else {
                                            pal().text
                                        }),
                                )
                                .truncate(),
                            );
                            if screen.primary {
                                controls::chip(
                                    ui,
                                    crate::i18n::settings::display_t(crate::i18n::lang())
                                        .primary_chip,
                                    pal().accent_light,
                                );
                            }
                            if is_current {
                                controls::chip(
                                    ui,
                                    crate::i18n::settings::display_t(crate::i18n::lang())
                                        .current_chip,
                                    pal().green,
                                );
                            }
                        });
                        let detail = if screen.refresh_hz > 0 {
                            format!(
                                "{} · {} Hz · DPI {}",
                                kind_label(screen.display.kind),
                                screen.refresh_hz,
                                dpi_label(screen.display.current_dpi)
                            )
                        } else {
                            format!(
                                "{} · DPI {}",
                                kind_label(screen.display.kind),
                                dpi_label(screen.display.current_dpi)
                            )
                        };
                        muted_label(ui, &detail);
                        if blocked {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().interact_size.y = 0.0;
                                ui.add(egui::Spinner::new().size(16.0));
                                ui.label(
                                    RichText::new(
                                        crate::i18n::settings::display_t(crate::i18n::lang())
                                            .switching_ellipsis,
                                    )
                                    .size(theme::SMALL)
                                    .color(pal().amber),
                                );
                            });
                        }
                        let pip_item = if is_pip {
                            (
                                crate::i18n::settings::display_t(crate::i18n::lang())
                                    .pip_close_short
                                    .to_owned(),
                                enabled,
                                false,
                            )
                        } else {
                            (
                                crate::i18n::settings::display_t(crate::i18n::lang())
                                    .pip_short
                                    .to_owned(),
                                enabled,
                                false,
                            )
                        };
                        if let Some(hit) = button_strip(
                            ui,
                            &[
                                (
                                    crate::i18n::settings::display_t(crate::i18n::lang())
                                        .watch
                                        .to_owned(),
                                    enabled,
                                    true,
                                ),
                                pip_item,
                            ],
                        ) {
                            action = Some(if hit == 0 {
                                ScreenPickerAction::WatchScreen {
                                    screen_id: screen.id,
                                    pip: false,
                                }
                            } else if is_pip {
                                ScreenPickerAction::TogglePipScreen(screen.id)
                            } else {
                                ScreenPickerAction::WatchScreen {
                                    screen_id: screen.id,
                                    pip: true,
                                }
                            });
                        }
                    });
                ui.add_space(4.0);
            }
        },
    );

    let cameras = handle.cameras();
    controls::section(
        ui,
        crate::i18n::settings::display_t(crate::i18n::lang()).kind_camera,
        "",
        |ui| {
            if !cameras.is_empty() {
                for (idx, cam) in cameras.iter().enumerate() {
                    if idx > 0 {
                        ui.separator();
                    }
                    ui.label(
                        RichText::new(camera_name(cam))
                            .size(theme::BODY)
                            .color(pal().text),
                    );
                    let mut detail = format!("ID {}", cam.id);
                    if let Some(s) = snapshot
                        .screens
                        .iter()
                        .find(|s| s.id == cam.id && s.display.is_camera())
                    {
                        let (w, h) = if s.width > 0 {
                            (s.width, s.height)
                        } else {
                            (s.display.current.width, s.display.current.height)
                        };
                        detail = format!("{w} × {h} · {detail}");
                    }
                    muted_label(ui, &detail);
                    if !cam.unavailable.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&cam.unavailable)
                                    .size(theme::SMALL)
                                    .color(pal().amber),
                            )
                            .wrap(),
                        );
                    } else if !cam.chosen_by.is_empty() {
                        muted_label(ui, &(t().camera.chosen_by)(&cam.chosen_by));
                    }
                    let can_open = cam.unavailable.is_empty() && !snapshot.topology.blocks(cam.id);
                    if let Some(0) = button_strip(
                        ui,
                        &[(
                            crate::i18n::settings::display_t(crate::i18n::lang())
                                .watch_camera
                                .to_owned(),
                            can_open,
                            true,
                        )],
                    ) {
                        action = Some(ScreenPickerAction::OpenCamera { camera_id: cam.id });
                    }
                }
            } else {
                let fallback: Vec<&RemoteScreen> = snapshot
                    .screens
                    .iter()
                    .filter(|s| s.display.is_camera())
                    .collect();
                if fallback.is_empty() {
                    muted_label(
                        ui,
                        crate::i18n::settings::display_t(crate::i18n::lang()).no_cameras_reported,
                    );
                }
                for (idx, s) in fallback.iter().enumerate() {
                    if idx > 0 {
                        ui.separator();
                    }
                    ui.label(
                        RichText::new(screen_title(s))
                            .size(theme::BODY)
                            .color(pal().text),
                    );
                    let can_open = !snapshot.topology.blocks(s.id);
                    if let Some(0) = button_strip(
                        ui,
                        &[(
                            crate::i18n::settings::display_t(crate::i18n::lang())
                                .watch_camera
                                .to_owned(),
                            can_open,
                            true,
                        )],
                    ) {
                        action = Some(ScreenPickerAction::OpenCamera { camera_id: s.id });
                    }
                }
            }
        },
    );

    action
}

// -- display settings & topology -------------------------------------------

fn origin_for_topology(state: &DisplayUiState, snapshot: &StreamControlSnapshot) -> Option<i32> {
    if snapshot
        .screens
        .iter()
        .any(|s| s.id == state.selected_screen)
    {
        Some(state.selected_screen)
    } else {
        snapshot.screens.first().map(|s| s.id)
    }
}

fn draw_topology_banner(
    ui: &mut egui::Ui,
    snapshot: &StreamControlSnapshot,
) -> Option<DisplaySettingsAction> {
    let status = &snapshot.topology;
    let mut action = None;
    if !status.dismissed && (status.pending || status.error || !status.message.is_empty()) {
        let color = if status.error {
            pal().red
        } else if status.pending {
            pal().amber
        } else {
            pal().muted
        };
        controls::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if status.pending {
                    ui.add(egui::Spinner::new().size(18.0));
                }
                let text = if status.message.is_empty() {
                    crate::i18n::settings::display_t(crate::i18n::lang())
                        .topology_switching_default
                        .to_owned()
                } else {
                    status.message.clone()
                };
                ui.add(
                    egui::Label::new(RichText::new(text).size(theme::SMALL).color(color)).wrap(),
                );
            });
            if let Some(0) = button_strip(
                ui,
                &[(
                    crate::i18n::settings::display_t(crate::i18n::lang())
                        .close_notice
                        .to_owned(),
                    true,
                    false,
                )],
            ) {
                action = Some(DisplaySettingsAction::DismissTopology);
            }
        });
        ui.add_space(8.0);
    }
    action
}

fn draw_topology_controls(
    ui: &mut egui::Ui,
    snapshot: &StreamControlSnapshot,
    state: &mut DisplayUiState,
) -> Option<DisplaySettingsAction> {
    let mut out = draw_topology_banner(ui, snapshot);
    let origin = origin_for_topology(state, snapshot);
    let topology_idle = !snapshot.topology.pending || snapshot.topology.dismissed;
    let base_enabled = snapshot.ready && topology_idle && origin.is_some();
    let selected = snapshot
        .screens
        .iter()
        .find(|s| s.id == state.selected_screen);

    // Virtual screens (create & remove).
    controls::section(
        ui,
        crate::i18n::settings::display_t(crate::i18n::lang()).virtual_screens_section,
        "",
        |ui| {
            ui.label(
                RichText::new(
                    crate::i18n::settings::display_t(crate::i18n::lang()).new_virtual_screen,
                )
                .size(theme::BODY)
                .color(pal().text),
            );
            let presets = [(1920u32, 1080u32), (2560, 1440), (1280, 720)];
            let preset_opts: Vec<(u32, String, bool)> = presets
                .iter()
                .enumerate()
                .map(|(i, (w, h))| (i as u32, format!("{w} × {h}"), base_enabled))
                .collect();
            let picked_preset = presets
                .iter()
                .position(|(w, h)| *w == state.custom_width && *h == state.custom_height)
                .map(|i| i as u32);
            if let Some(idx) = choice_grid(ui, &preset_opts, picked_preset) {
                let (w, h) = presets[idx];
                state.custom_width = w;
                state.custom_height = h;
            }
            muted_label(
                ui,
                &crate::i18n::settings::fmt_custom_size_note(
                    crate::i18n::lang(),
                    state.custom_width,
                    state.custom_height,
                ),
            );
            let size_edit_enabled = base_enabled;
            let width_row = [
                (
                    crate::i18n::settings::display_t(crate::i18n::lang())
                        .width_minus
                        .to_owned(),
                    size_edit_enabled && state.custom_width > 320,
                    false,
                ),
                (
                    crate::i18n::settings::display_t(crate::i18n::lang())
                        .width_plus
                        .to_owned(),
                    size_edit_enabled && state.custom_width < 7680,
                    false,
                ),
            ];
            if let Some(hit) = button_strip(ui, &width_row) {
                if hit == 0 {
                    state.custom_width = state.custom_width.saturating_sub(160).max(320);
                } else {
                    state.custom_width = (state.custom_width + 160).min(7680);
                }
            }
            let height_row = [
                (
                    crate::i18n::settings::display_t(crate::i18n::lang())
                        .height_minus
                        .to_owned(),
                    size_edit_enabled && state.custom_height > 200,
                    false,
                ),
                (
                    crate::i18n::settings::display_t(crate::i18n::lang())
                        .height_plus
                        .to_owned(),
                    size_edit_enabled && state.custom_height < 4320,
                    false,
                ),
            ];
            if let Some(hit) = button_strip(ui, &height_row) {
                if hit == 0 {
                    state.custom_height = state.custom_height.saturating_sub(90).max(200);
                } else {
                    state.custom_height = (state.custom_height + 90).min(4320);
                }
            }
            if !snapshot.topology_support.create
                && let Some(reason) = snapshot.topology_support.create_unavailable
            {
                muted_label(ui, reason);
            }
            let create_enabled = base_enabled
                && snapshot.topology_support.create
                && state.custom_width > 0
                && state.custom_height > 0;
            if let (Some(origin_id), Some(0)) = (
                origin,
                button_strip(
                    ui,
                    &[(
                        crate::i18n::settings::display_t(crate::i18n::lang())
                            .create_virtual_screen
                            .to_owned(),
                        create_enabled,
                        true,
                    )],
                ),
            ) {
                out = Some(DisplaySettingsAction::ApplyTopology {
                    origin: origin_id,
                    action: DisplayTopologyAction::Create {
                        width: state.custom_width,
                        height: state.custom_height,
                    },
                });
            }

            let virtuals: Vec<&RemoteScreen> = snapshot
                .screens
                .iter()
                .filter(|s| s.display.kind == DisplayKind::Virtual)
                .collect();
            if virtuals.is_empty() {
                muted_label(
                    ui,
                    crate::i18n::settings::display_t(crate::i18n::lang())
                        .no_removable_virtual_screens,
                );
            } else {
                ui.label(
                    RichText::new(
                        crate::i18n::settings::display_t(crate::i18n::lang())
                            .remove_virtual_screen_title,
                    )
                    .size(theme::BODY)
                    .color(pal().text),
                );
                let removable = base_enabled
                    && snapshot.topology_support.resolution_conversion
                    && snapshot.screens.len() > 1;
                for v in &virtuals {
                    let confirming = state.confirm_remove_screen == Some(v.id);
                    let enabled = removable && !snapshot.topology.blocks(v.id);
                    let label = if confirming {
                        crate::i18n::settings::fmt_confirm_remove(
                            crate::i18n::lang(),
                            &(screen_title(v)),
                        )
                    } else {
                        crate::i18n::settings::fmt_remove_named(
                            crate::i18n::lang(),
                            &(screen_title(v)),
                        )
                    };
                    let mut items = vec![(label, enabled, confirming)];
                    if confirming {
                        items.push((
                            crate::i18n::settings::display_t(crate::i18n::lang())
                                .cancel
                                .to_owned(),
                            true,
                            false,
                        ));
                    }
                    if let (Some(origin_id), Some(hit)) = (origin, button_strip(ui, &items)) {
                        if confirming && hit == 1 {
                            state.confirm_remove_screen = None;
                        } else if confirming {
                            state.confirm_remove_screen = None;
                            out = Some(DisplaySettingsAction::ApplyTopology {
                                origin: origin_id,
                                action: DisplayTopologyAction::Remove { screen_id: v.id },
                            });
                        } else if enabled {
                            state.confirm_remove_screen = Some(v.id);
                        }
                    }
                }
            }
            if let Some(id) = state.confirm_remove_screen
                && !snapshot.screens.iter().any(|s| s.id == id)
            {
                state.confirm_remove_screen = None;
            }
        },
    );

    // Super screen (exclusive display).
    controls::section(
        ui,
        crate::i18n::settings::display_t(crate::i18n::lang()).kind_exclusive,
        "",
        |ui| {
            muted_label(
                ui,
                crate::i18n::settings::display_t(crate::i18n::lang()).super_screen_note,
            );
            let mut kinds: Vec<bool> = Vec::new(); // true = Enter, false = Exit
            let mut items: Vec<(String, bool, bool)> = Vec::new();
            let w = if state.custom_width > 0 {
                state.custom_width
            } else {
                snapshot.local_display.width.max(1)
            };
            let h = if state.custom_height > 0 {
                state.custom_height
            } else {
                snapshot.local_display.height.max(1)
            };
            if snapshot.topology_support.enter {
                kinds.push(true);
                items.push((
                    crate::i18n::settings::fmt_enter_super_screen(crate::i18n::lang(), w, h),
                    base_enabled && snapshot.topology_support.resolution_conversion,
                    true,
                ));
            }
            if snapshot.topology_support.exit {
                kinds.push(false);
                items.push((
                    crate::i18n::settings::display_t(crate::i18n::lang())
                        .exit_super_screen
                        .to_owned(),
                    base_enabled && snapshot.topology_support.resolution_conversion,
                    false,
                ));
            }
            if kinds.is_empty() {
                muted_label(
                    ui,
                    crate::i18n::settings::display_t(crate::i18n::lang())
                        .super_screen_unsupported_state,
                );
            } else if let (Some(origin_id), Some(hit)) = (origin, button_strip(ui, &items)) {
                if kinds[hit] && snapshot.topology_support.resolution_conversion {
                    let dpi = if state.custom_dpi > 0 {
                        state.custom_dpi
                    } else {
                        selected
                            .map(|s| s.display.current_dpi)
                            .filter(|d| *d > 0)
                            .unwrap_or(100)
                    };
                    out = Some(DisplaySettingsAction::ApplyTopology {
                        origin: origin_id,
                        action: DisplayTopologyAction::Enter {
                            width: w,
                            height: h,
                            dpi,
                        },
                    });
                } else if !kinds[hit] && snapshot.topology_support.resolution_conversion {
                    out = Some(DisplaySettingsAction::ApplyTopology {
                        origin: origin_id,
                        action: DisplayTopologyAction::Exit,
                    });
                }
            }
            ui.label(
                RichText::new(
                    crate::i18n::settings::display_t(crate::i18n::lang()).super_screen_dpi,
                )
                .size(theme::SMALL)
                .color(pal().muted),
            );
            let cur_dpi = state.custom_dpi;
            let row = [
                (
                    crate::i18n::settings::display_t(crate::i18n::lang())
                        .scale_minus
                        .to_owned(),
                    cur_dpi > 50,
                    false,
                ),
                (
                    crate::i18n::settings::display_t(crate::i18n::lang())
                        .scale_plus
                        .to_owned(),
                    cur_dpi < 300,
                    false,
                ),
            ];
            if let Some(hit) = button_strip(ui, &row) {
                state.custom_dpi = if hit == 0 {
                    cur_dpi.saturating_sub(25).max(50)
                } else {
                    (cur_dpi + 25).min(300)
                };
            }
            muted_label(
                ui,
                &crate::i18n::settings::fmt_super_screen_dpi_value(
                    crate::i18n::lang(),
                    state.custom_dpi,
                ),
            );
        },
    );

    if snapshot.topology.pending && !snapshot.topology.dismissed {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
    }
    out
}

/// Per-screen resolution / DPI settings and topology controls.
///
/// Resolution and DPI are sent separately (matching `apply_display_change`,
/// which rejects combined `(Some, Some)` requests). Unlisted resolutions that
/// need a super screen are routed through `DisplayTopologyAction::Resolution`
/// via `plan_display_request`. Topology actions remain available even when
/// `display_settings_supported` is false, provided `topology_support` allows
/// them.
pub fn show_display_settings(
    ui: &mut egui::Ui,
    handle: &StreamControlHandle,
    state: &mut DisplayUiState,
) -> Option<DisplaySettingsAction> {
    let snapshot = handle.snapshot();
    let screens = non_camera_screens(&snapshot);
    let mut out = None;

    // Validate / auto-select the screen before rendering chips.
    let valid_selected = screens.iter().any(|s| s.id == state.selected_screen);
    if !valid_selected {
        let next = if state.selected_screen == -1 {
            snapshot
                .remote_display
                .map(|r| r.screen_id)
                .filter(|id| screens.iter().any(|s| s.id == *id))
                .or_else(|| screens.first().map(|s| s.id))
        } else {
            screens.first().map(|s| s.id)
        };
        if let Some(id) = next {
            state.selected_screen = id;
            state.resolution_choice = None;
            state.dpi_choice = None;
            state.resolution_index = 0;
            state.dpi_index = 0;
        } else {
            state.selected_screen = -1;
        }
    }

    controls::section(
        ui,
        crate::i18n::settings::display_t(crate::i18n::lang()).display_settings_section,
        "",
        |ui| {
            if screens.is_empty() {
                muted_label(
                    ui,
                    crate::i18n::settings::display_t(crate::i18n::lang()).no_configurable_displays,
                );
            } else {
                let chip_opts: Vec<(i32, String, bool)> = screens
                    .iter()
                    .map(|s| (s.id, short_screen_label(s), true))
                    .collect();
                if let Some(idx) = choice_grid(ui, &chip_opts, Some(state.selected_screen)) {
                    let id = chip_opts[idx].0;
                    if id != state.selected_screen {
                        state.selected_screen = id;
                        state.resolution_choice = None;
                        state.dpi_choice = None;
                        state.resolution_index = 0;
                        state.dpi_index = 0;
                        state.confirm_remove_screen = None;
                    }
                }
            }
        },
    );

    if !state.notice.is_empty() {
        controls::banner(ui, Icon::Alert, &state.notice, pal().red);
        ui.add_space(8.0);
    }

    let selected = screens
        .iter()
        .copied()
        .find(|s| s.id == state.selected_screen);
    if let Some(screen) = selected {
        let d = &screen.display;
        let cur_mode = d.current;
        let mut info_line = crate::i18n::settings::fmt_screen_current_mode_dpi(
            crate::i18n::lang(),
            kind_label(d.kind),
            cur_mode.width,
            cur_mode.height,
            dpi_label(d.current_dpi),
        );
        if d.recommended_dpi > 0 {
            info_line.push_str(&crate::i18n::settings::fmt_recommended_suffix(
                crate::i18n::lang(),
                dpi_label(d.recommended_dpi),
            ));
        }
        if d.hdr {
            info_line
                .push_str(crate::i18n::settings::display_t(crate::i18n::lang()).hdr_enabled_suffix);
        } else if d.hdr_available {
            info_line.push_str(
                crate::i18n::settings::display_t(crate::i18n::lang()).hdr_supported_suffix,
            );
        }

        controls::section(
            ui,
            crate::i18n::settings::display_t(crate::i18n::lang()).current_screen_section,
            "",
            |ui| {
                ui.label(
                    RichText::new(&info_line)
                        .size(theme::SMALL)
                        .color(pal().text),
                );
                if !snapshot.display_settings_supported {
                    controls::banner(
                        ui,
                        Icon::Alert,
                        crate::i18n::settings::display_t(crate::i18n::lang())
                            .display_capability_unavailable_banner,
                        pal().amber,
                    );
                }
            },
        );

        // Resolution.
        controls::section(
            ui,
            crate::i18n::settings::display_t(crate::i18n::lang()).resolution_section,
            &state.resolution_choice.map_or(
                crate::i18n::settings::display_t(crate::i18n::lang())
                    .keep_current
                    .to_owned(),
                |c| {
                    d.mode_of(c).map_or_else(
                        || {
                            crate::i18n::settings::display_t(crate::i18n::lang())
                                .selected_label
                                .to_owned()
                        },
                        |m| m.label(),
                    )
                },
            ),
            |ui| {
                let local = (snapshot.local_display.width, snapshot.local_display.height);
                let allow_conv = snapshot.topology_support.resolution_conversion;
                let mut opts: Vec<(usize, String, bool)> = Vec::new();
                // `None` (keep current) is represented by index 0 in the grid.
                let raw = resolution_choices(screen, local, allow_conv);
                let mut values: Vec<Option<DisplayResolution>> = vec![None];
                opts.push((
                    0usize,
                    crate::i18n::settings::display_t(crate::i18n::lang())
                        .keep_current
                        .to_owned(),
                    true,
                ));
                for (i, (choice, label)) in raw.iter().enumerate() {
                    let can_show = d.shows(*choice);
                    let enabled = can_show || allow_conv;
                    values.push(Some(*choice));
                    opts.push((i + 1, label.clone(), enabled));
                }
                let selected_idx = state
                    .resolution_choice
                    .and_then(|c| values.iter().position(|v| *v == Some(c)));
                if let Some(idx) = choice_grid(ui, &opts, selected_idx) {
                    state.resolution_choice = values[idx];
                    state.resolution_index = idx;
                }
                state.resolution_index = state.resolution_index.min(opts.len().saturating_sub(1));
                if !allow_conv && raw.iter().any(|(c, _)| !d.shows(*c)) {
                    muted_label(
                        ui,
                        crate::i18n::settings::display_t(crate::i18n::lang())
                            .gray_resolution_needs_super,
                    );
                }

                let plan = plan_display_request(
                    state.selected_screen,
                    screen,
                    state.resolution_choice,
                    None,
                    allow_conv,
                );
                let (apply_enabled, label) = match &plan {
                    DisplayRequestPlan::Direct(req) => {
                        let ok = snapshot.ready
                            && snapshot.display_settings_supported
                            && req.resolution.is_some();
                        (
                            ok,
                            crate::i18n::settings::display_t(crate::i18n::lang())
                                .apply_resolution
                                .to_owned(),
                        )
                    }
                    DisplayRequestPlan::Topology(_) => {
                        let ok = snapshot.ready
                            && allow_conv
                            && (!snapshot.topology.pending || snapshot.topology.dismissed);
                        (
                            ok,
                            crate::i18n::settings::display_t(crate::i18n::lang())
                                .apply_resolution_super
                                .to_owned(),
                        )
                    }
                };
                if let Some(0) = button_strip(ui, &[(label, apply_enabled, true)]) {
                    match plan {
                        DisplayRequestPlan::Direct(request) => {
                            out = Some(DisplaySettingsAction::Apply {
                                screen_id: state.selected_screen,
                                request,
                            });
                        }
                        DisplayRequestPlan::Topology(action) => {
                            out = Some(DisplaySettingsAction::ApplyTopology {
                                origin: state.selected_screen,
                                action,
                            });
                        }
                    }
                }
            },
        );

        // DPI (always sent with resolution: None).
        controls::section(
            ui,
            crate::i18n::settings::display_t(crate::i18n::lang()).dpi_section,
            &state.dpi_choice.map_or_else(String::new, dpi_label),
            |ui| {
                if state.dpi_choice.is_none() {
                    state.dpi_choice = (d.current_dpi > 0)
                        .then_some(d.current_dpi)
                        .or_else(|| d.dpis.first().copied());
                    if let Some(cur) = state.dpi_choice {
                        state.custom_dpi = cur;
                    }
                }
                let dpis = dpi_choices(screen);
                if dpis.is_empty() {
                    muted_label(
                        ui,
                        crate::i18n::settings::display_t(crate::i18n::lang()).dpi_not_reported,
                    );
                } else {
                    let opts: Vec<(u32, String, bool)> = dpis
                        .iter()
                        .map(|dpi| (*dpi, dpi_label(*dpi), d.dpis.contains(dpi)))
                        .collect();
                    if let Some(idx) = choice_grid(ui, &opts, state.dpi_choice) {
                        let dpi = dpis[idx];
                        state.dpi_choice = Some(dpi);
                        state.custom_dpi = dpi;
                        state.dpi_index = idx;
                    }
                    state.dpi_index = state.dpi_index.min(dpis.len().saturating_sub(1));
                }
                if !snapshot.dpi_settings_supported {
                    muted_label(
                        ui,
                        crate::i18n::settings::display_t(crate::i18n::lang())
                            .dpi_capability_unavailable,
                    );
                }
                let dpi_ok = state
                    .dpi_choice
                    .is_some_and(|dpi| dpi > 0 && d.dpis.contains(&dpi));
                let enabled = snapshot.ready
                    && snapshot.display_settings_supported
                    && snapshot.dpi_settings_supported
                    && dpi_ok;
                if !enabled && state.dpi_choice.is_some_and(|dpi| !d.dpis.contains(&dpi)) {
                    muted_label(
                        ui,
                        crate::i18n::settings::display_t(crate::i18n::lang())
                            .dpi_not_in_supported_list,
                    );
                }
                let req = match plan_display_request(
                    state.selected_screen,
                    screen,
                    None,
                    state.dpi_choice,
                    false,
                ) {
                    DisplayRequestPlan::Direct(r) => r,
                    DisplayRequestPlan::Topology(_) => DisplayChangeRequest {
                        resolution: None,
                        dpi: state.dpi_choice,
                    },
                };
                if let Some(0) = button_strip(
                    ui,
                    &[(
                        crate::i18n::settings::display_t(crate::i18n::lang())
                            .apply_dpi
                            .to_owned(),
                        enabled,
                        true,
                    )],
                ) {
                    out = Some(DisplaySettingsAction::Apply {
                        screen_id: state.selected_screen,
                        request: req,
                    });
                }
            },
        );

        // Pending / settled change status for this screen.
        let id = state.selected_screen;
        if let Some(status) = snapshot.display_changes.get(&id) {
            let pending = status.pending || handle.display_change_pending(id);
            if pending || !status.message.is_empty() {
                controls::section(
                    ui,
                    crate::i18n::settings::display_t(crate::i18n::lang()).apply_status_section,
                    "",
                    |ui| {
                        let color = if status.error {
                            pal().red
                        } else if pending {
                            pal().text
                        } else {
                            pal().muted
                        };
                        ui.horizontal(|ui| {
                            if pending {
                                ui.add(egui::Spinner::new().size(18.0));
                            }
                            let msg = if status.message.is_empty() {
                                crate::i18n::settings::display_t(crate::i18n::lang())
                                    .waiting_host_confirm
                                    .to_owned()
                            } else {
                                status.message.clone()
                            };
                            ui.add(
                                egui::Label::new(
                                    RichText::new(msg).size(theme::SMALL).color(color),
                                )
                                .wrap(),
                            );
                        });
                        if pending {
                            if let Some(0) = button_strip(
                                ui,
                                &[(
                                    crate::i18n::settings::display_t(crate::i18n::lang())
                                        .stop_waiting
                                        .to_owned(),
                                    true,
                                    false,
                                )],
                            ) {
                                out = Some(DisplaySettingsAction::CancelChange { screen_id: id });
                            }
                            ui.ctx()
                                .request_repaint_after(std::time::Duration::from_millis(200));
                        }
                    },
                );
            }
        }
    }

    if let Some(a) = draw_topology_controls(ui, &snapshot, state) {
        out = Some(a);
    }
    out
}

// -- camera controls -------------------------------------------------------

/// Parameters in effect for this viewer (`running` / `custom` / `owner`).
fn current_camera_params(info: &CameraInfo) -> Params {
    info.running
        .or(info.custom)
        .or(info.owner)
        .map(|p| p.params())
        .unwrap_or_default()
}

fn mode_label(mode: &Mode) -> String {
    crate::i18n::settings::fmt_camera_mode_label(
        crate::i18n::lang(),
        mode.width,
        mode.height,
        mode.fps(),
    )
}

/// Camera selector, parameters (mode / mirror / rotation) and picture
/// adjustments reported by the host in `CameraInfo.controls`.
pub fn show_camera_controls(
    ui: &mut egui::Ui,
    handle: &StreamControlHandle,
    state: &mut DisplayUiState,
) -> Option<CameraAction> {
    let mut out = None;
    let cameras = handle.cameras();
    if let Some(err) = handle.camera_error() {
        controls::banner(ui, Icon::Alert, &err, pal().red);
        ui.add_space(8.0);
    }

    if cameras.is_empty() {
        let fallback = handle
            .snapshot()
            .screens
            .into_iter()
            .filter(|s| s.display.is_camera())
            .collect::<Vec<_>>();
        controls::section(
            ui,
            crate::i18n::settings::display_t(crate::i18n::lang()).camera_controls_section,
            "",
            |ui| {
                if fallback.is_empty() {
                    muted_label(
                        ui,
                        crate::i18n::settings::display_t(crate::i18n::lang()).no_cameras_reported,
                    );
                } else {
                    muted_label(
                        ui,
                        crate::i18n::settings::display_t(crate::i18n::lang())
                            .camera_video_source_only,
                    );
                    for s in &fallback {
                        ui.label(
                            RichText::new(screen_title(s))
                                .size(theme::BODY)
                                .color(pal().text),
                        );
                        if let Some(0) = button_strip(
                            ui,
                            &[(
                                crate::i18n::settings::display_t(crate::i18n::lang())
                                    .open_video
                                    .to_owned(),
                                true,
                                true,
                            )],
                        ) {
                            out = Some(CameraAction::Open(s.id));
                        }
                    }
                }
            },
        );
        return out;
    }

    if !cameras.iter().any(|c| c.id == state.camera_id) {
        state.camera_id = cameras[0].id;
    }

    controls::section(
        ui,
        crate::i18n::settings::display_t(crate::i18n::lang()).kind_camera,
        "",
        |ui| {
            let opts: Vec<(i32, String, bool)> = cameras
                .iter()
                .map(|c| (c.id, camera_name(c), true))
                .collect();
            if let Some(idx) = choice_grid(ui, &opts, Some(state.camera_id)) {
                state.camera_id = opts[idx].0;
            }
        },
    );

    let Some(info) = cameras.iter().find(|c| c.id == state.camera_id) else {
        return out;
    };
    let id = info.id;
    let chosen = handle.chosen_camera_params(id);
    let current = current_camera_params(info);
    let effective = chosen.unwrap_or(current);

    if !info.unavailable.is_empty() {
        controls::banner(ui, Icon::Alert, &info.unavailable, pal().amber);
        ui.add_space(8.0);
    } else if !info.chosen_by.is_empty() {
        muted_label(ui, &(t().camera.chosen_by)(&info.chosen_by));
    }

    controls::section(
        ui,
        crate::i18n::settings::display_t(crate::i18n::lang()).picture_and_params_section,
        "",
        |ui| {
            let mode_text = effective
                .mode
                .map_or_else(|| t().camera.automatic.to_owned(), |m| mode_label(&m));
            ui.label(
                RichText::new(crate::i18n::settings::fmt_camera_current_mode(
                    crate::i18n::lang(),
                    &(mode_text),
                ))
                .size(theme::BODY)
                .color(pal().text),
            );
            muted_label(
                ui,
                if chosen.is_some() {
                    crate::i18n::settings::display_t(crate::i18n::lang()).params_saved_local
                } else if info.custom.is_some() {
                    crate::i18n::settings::display_t(crate::i18n::lang()).params_session_custom
                } else {
                    crate::i18n::settings::display_t(crate::i18n::lang()).params_owner_default
                },
            );
            let open_enabled = info.unavailable.is_empty();
            let buttons = [
                (
                    crate::i18n::settings::display_t(crate::i18n::lang())
                        .open_video
                        .to_owned(),
                    open_enabled,
                    true,
                ),
                (
                    crate::i18n::settings::display_t(crate::i18n::lang())
                        .restore_default
                        .to_owned(),
                    true,
                    false,
                ),
            ];
            if let Some(hit) = button_strip(ui, &buttons) {
                if hit == 0 && open_enabled {
                    out = Some(CameraAction::Open(id));
                } else if hit == 1 {
                    out = Some(CameraAction::SetParams { id, params: None });
                }
            }

            // Build params base the same way desktop does (`camera_menu.rs` apply).
            let base = |change: &dyn Fn(&mut Params)| -> Params {
                let mut p = chosen
                    .or_else(|| info.custom.or(info.owner).map(|c| c.params()))
                    .unwrap_or_default();
                if p.mode.is_none() {
                    p.mode = current.mode;
                }
                change(&mut p);
                p
            };

            // Mirror.
            let mut mirror = effective.orientation.mirror;
            if ui
                .checkbox(
                    &mut mirror,
                    RichText::new(t().camera.mirror)
                        .size(theme::BODY)
                        .color(pal().text),
                )
                .changed()
            {
                let p = base(&|p| p.orientation.mirror = mirror);
                out = Some(CameraAction::SetParams {
                    id,
                    params: Some(p),
                });
            }

            // Rotation.
            ui.label(
                RichText::new(t().camera.rotation)
                    .size(theme::SMALL)
                    .color(pal().muted),
            );
            let turns_opts: Vec<(u8, String, bool)> = (0..4u8)
                .map(|t| (t, format!("{}°", u32::from(t) * 90), true))
                .collect();
            if let Some(idx) = choice_grid(
                ui,
                &turns_opts,
                Some(effective.orientation.quarter_turns % 4),
            ) {
                let turns = turns_opts[idx].0;
                if turns != effective.orientation.quarter_turns % 4 {
                    let p = base(&|p| p.orientation.quarter_turns = turns);
                    out = Some(CameraAction::SetParams {
                        id,
                        params: Some(p),
                    });
                }
            }

            // Resolution / frame-rate modes (deduplicated by size + fps).
            if !info.modes.is_empty() {
                ui.label(
                    RichText::new(t().camera.mode)
                        .size(theme::SMALL)
                        .color(pal().muted),
                );
                let mut unique: Vec<Mode> = Vec::new();
                for m in info.modes.iter().filter_map(|m| m.mode()) {
                    if unique
                        .iter()
                        .any(|u| u.width == m.width && u.height == m.height && u.fps() == m.fps())
                    {
                        continue;
                    }
                    unique.push(m);
                }
                unique.truncate(8);
                let mode_opts: Vec<(usize, String, bool)> = unique
                    .iter()
                    .enumerate()
                    .map(|(i, m)| (i, mode_label(m), true))
                    .collect();
                let selected_idx = effective.mode.and_then(|em| {
                    unique.iter().position(|u| {
                        u.width == em.width && u.height == em.height && u.fps() == em.fps()
                    })
                });
                if let Some(idx) = choice_grid(ui, &mode_opts, selected_idx) {
                    let m = unique[idx];
                    let p = base(&|p| p.mode = Some(m));
                    out = Some(CameraAction::SetParams {
                        id,
                        params: Some(p),
                    });
                }
            }
        },
    );

    controls::section(ui, t().camera.adjustments, "", |ui| {
        if info.controls.is_empty() {
            muted_label(
                ui,
                crate::i18n::settings::display_t(crate::i18n::lang()).no_camera_adjustments,
            );
        }
        for (idx, ctl) in info.controls.iter().enumerate() {
            let Ok(kind) = CameraControlKind::try_from(ctl.control) else {
                continue;
            };
            let control = Control::from(kind);
            if idx > 0 {
                ui.add_space(4.0);
            }
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(control_label(control))
                        .size(theme::BODY)
                        .color(pal().text),
                );
                if ctl.can_auto {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mut auto = ctl.auto;
                        if ui
                            .checkbox(
                                &mut auto,
                                RichText::new(t().camera.automatic)
                                    .size(theme::SMALL)
                                    .color(pal().muted),
                            )
                            .changed()
                        {
                            out = Some(CameraAction::Adjust {
                                id,
                                control,
                                value: ctl.value,
                                auto,
                            });
                        }
                    });
                }
            });
            let step = ctl.step.max(1);
            let manual_enabled = !ctl.auto;
            let can_less = manual_enabled && ctl.value > ctl.minimum;
            let can_more = manual_enabled && ctl.value < ctl.maximum;
            let row_w = ui.available_width();
            let gap = ui.spacing().item_spacing.x;
            let side = 56.0;
            let mid = (row_w - 2.0 * (side + gap)).max(40.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                let less = tap_button(ui, side, "−", can_less, false).clicked();
                let (rect, _) =
                    ui.allocate_exact_size(vec2(mid, theme::CONTROL_HEIGHT), egui::Sense::hover());
                let val_text = if ctl.auto {
                    format!("{} · {}", ctl.value, t().camera.automatic)
                } else {
                    ctl.value.to_string()
                };
                let galley = ui.painter().layout_no_wrap(
                    val_text,
                    egui::FontId::proportional(theme::SMALL),
                    if ctl.auto { pal().muted } else { pal().text },
                );
                if ui.is_rect_visible(rect) {
                    ui.painter().galley(
                        rect.center() - galley.size() / 2.0,
                        galley,
                        if ctl.auto { pal().muted } else { pal().text },
                    );
                }
                let more = tap_button(ui, side, "+", can_more, false).clicked();
                if less || more {
                    let next = if less {
                        (ctl.value.saturating_sub(step)).max(ctl.minimum)
                    } else {
                        (ctl.value.saturating_add(step)).min(ctl.maximum)
                    };
                    out = Some(CameraAction::Adjust {
                        id,
                        control,
                        value: next,
                        auto: false,
                    });
                }
            });
        }
    });

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, Pos2, Shape};
    use farwing_client_core::account::feature_ability::FeaturePolicy;
    use farwing_client_core::diagnostics::performance::PerformanceMonitor;
    use farwing_client_core::features::stream_control::camera::{
        CameraControl, CameraFormat, CameraMode, CameraParams, Cameras,
    };
    use farwing_client_core::features::stream_control::controller::handle::{
        ControlEndpoints, OutgoingControlMessage, RemoteDisplayMode,
    };
    use farwing_client_core::features::stream_control::wire;
    use farwing_client_core::media::{ConnectionMediaOptions, LocalDisplayInfo};
    use farwing_client_core::protocol::{host_event, peer};

    fn collect_shape(shape: &Shape, out: &mut Vec<(String, Pos2)>) {
        match shape {
            Shape::Vec(v) => v.iter().for_each(|s| collect_shape(s, out)),
            Shape::Text(text) => out.push((
                text.galley.job.text.clone(),
                text.pos + text.galley.rect.center().to_vec2(),
            )),
            _ => {}
        }
    }

    struct FrameOut<A> {
        action: Option<A>,
        labels: Vec<(String, Pos2)>,
    }

    impl<A> FrameOut<A> {
        fn center(&self, label: &str, nth: usize) -> Pos2 {
            let mut matches: Vec<Pos2> = self
                .labels
                .iter()
                .filter(|(t, _)| t == label)
                .map(|(_, p)| *p)
                .collect();
            matches.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
            matches.into_iter().nth(nth).unwrap_or_else(|| {
                panic!(
                    "label {label:?} (nth {nth}) not found in {:?}",
                    self.labels.iter().map(|l| &l.0).collect::<Vec<_>>()
                )
            })
        }

        fn has_label(&self, label: &str) -> bool {
            self.labels
                .iter()
                .any(|(t, _)| t == label || t.contains(label))
        }
    }

    fn run_view<A>(
        ctx: &egui::Context,
        events: Vec<Event>,
        mut draw: impl FnMut(&mut egui::Ui) -> Option<A>,
    ) -> FrameOut<A> {
        let mut labels = Vec::new();
        let mut action = None;
        for pass in 0..2 {
            let input = egui::RawInput {
                focused: true,
                events: if pass == 0 {
                    events.clone()
                } else {
                    Vec::new()
                },
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(440.0, 7000.0))),
                ..Default::default()
            };
            let mut frame = ctx.run_ui(input, |ui| {
                let r = draw(ui);
                if r.is_some() {
                    action = r;
                }
            });
            if pass == 1 {
                for clipped in &frame.shapes {
                    collect_shape(&clipped.shape, &mut labels);
                }
            }
            frame.textures_delta.clear();
        }
        FrameOut { action, labels }
    }

    fn tap(pos: Pos2) -> Vec<Event> {
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        vec![Event::PointerMoved(pos), button(true), button(false)]
    }

    fn bare_handle() -> (
        StreamControlHandle,
        tokio::sync::mpsc::UnboundedReceiver<OutgoingControlMessage>,
        tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    ) {
        let profile = ConnectionMediaOptions::default()
            .resolve(LocalDisplayInfo::FALLBACK)
            .unwrap();
        StreamControlHandle::new(
            profile,
            PerformanceMonitor::new(""),
            ControlEndpoints::watching(),
            peer::hello(&[]),
        )
    }

    fn wire_display(
        id: i32,
        name: &str,
        kind: DisplayKind,
        w: u32,
        h: u32,
        track: i32,
        modes: &[(u32, u32)],
        initial: Option<(u32, u32)>,
    ) -> wire::Display {
        wire::Display {
            id,
            kind: kind as i32,
            name: name.to_owned(),
            primary: id == 10,
            width: w,
            height: h,
            refresh_hz: 60,
            hdr: false,
            hdr_available: false,
            modes: modes
                .iter()
                .map(|(w, h)| wire::Size {
                    width: *w,
                    height: *h,
                })
                .collect(),
            preferred: None,
            initial: initial.map(|(width, height)| wire::Size { width, height }),
            scale: 100,
            recommended_scale: 125,
            scales: vec![100, 125, 150],
            track,
            mirror: false,
            quarter_turns: 0,
        }
    }

    /// Full session setup so `display_settings_supported`, `dpi_settings_supported`
    /// and topology support are live and `snapshot.ready` is true.
    fn ready_handle() -> (
        StreamControlHandle,
        tokio::sync::mpsc::UnboundedReceiver<OutgoingControlMessage>,
        tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    ) {
        let (handle, outgoing, replies) = bare_handle();
        handle.set_feature_policy(FeaturePolicy::direct());
        handle.set_data_channel_open(peer::channel::CONTROL, true);
        handle.set_data_channel_open(peer::channel::SESSION, true);
        handle.set_transport_connected(true);
        let host_hello = peer::hello(&[
            peer::feature::DISPLAY_CONFIG,
            peer::feature::DISPLAY_VIRTUAL,
        ]);
        handle
            .handle_protocol_message(&peer::hello_response(&host_hello, 8))
            .unwrap();
        handle
            .handle_protocol_message(&peer::hello_response(&host_hello, 8))
            .unwrap();
        handle
            .handle_protocol_message(&host_event::encode_permissions(vec![
                farwing_protocol::caps::DISPLAY.to_owned(),
            ]))
            .unwrap();
        let displays = vec![
            wire_display(
                10,
                "主显示器",
                DisplayKind::Physical,
                1920,
                1080,
                0,
                &[(1920, 1080), (1280, 720)],
                Some((3840, 2160)),
            ),
            wire_display(
                11,
                "虚拟副屏",
                DisplayKind::Virtual,
                1920,
                1080,
                1,
                &[],
                None,
            ),
            wire_display(
                20,
                "摄像头画面",
                DisplayKind::Camera,
                1280,
                720,
                2,
                &[],
                None,
            ),
        ];
        handle
            .handle_protocol_message(&wire::push(wire::SessionBody::Displays(wire::Displays {
                revision: 1,
                active: 10,
                displays,
            })))
            .unwrap();

        let cam_mode_1080 = CameraMode {
            width: 1920,
            height: 1080,
            fps_numerator: 30,
            fps_denominator: 1,
            format: CameraFormat::Nv12 as i32,
        };
        let cam_mode_720 = CameraMode {
            width: 1280,
            height: 720,
            fps_numerator: 30,
            fps_denominator: 1,
            format: CameraFormat::Mjpeg as i32,
        };
        let cam_a = CameraInfo {
            id: 20,
            name: "USB 摄像头".to_owned(),
            unavailable: String::new(),
            modes: vec![cam_mode_1080, cam_mode_720],
            owner: Some(CameraParams {
                mode: Some(cam_mode_1080),
                ..Default::default()
            }),
            custom: None,
            running: None,
            chosen_by: String::new(),
            controls: vec![
                CameraControl {
                    control: CameraControlKind::Brightness as i32,
                    minimum: -64,
                    maximum: 64,
                    step: 1,
                    default: 0,
                    value: 0,
                    can_auto: false,
                    auto: false,
                },
                CameraControl {
                    control: CameraControlKind::Exposure as i32,
                    minimum: 1,
                    maximum: 20,
                    step: 1,
                    default: 5,
                    value: 5,
                    can_auto: true,
                    auto: true,
                },
            ],
        };
        let cam_b = CameraInfo {
            id: 21,
            name: "会议摄像头".to_owned(),
            unavailable: "摄像头正被其他程序使用".to_owned(),
            modes: vec![],
            owner: None,
            custom: None,
            running: None,
            chosen_by: String::new(),
            controls: vec![],
        };
        handle
            .handle_protocol_message(&wire::push(wire::SessionBody::Cameras(Cameras {
                cameras: vec![cam_a, cam_b],
            })))
            .unwrap();
        (handle, outgoing, replies)
    }

    #[test]
    fn display_ui_state_default_values_match_spec() {
        let s = DisplayUiState::default();
        assert_eq!(s.selected_screen, -1);
        assert_eq!(s.camera_id, -1);
        assert_eq!(s.custom_width, 1920);
        assert_eq!(s.custom_height, 1080);
        assert_eq!(s.custom_dpi, 100);
        assert_eq!(s.resolution_index, 0);
        assert_eq!(s.dpi_index, 0);
        assert_eq!(s.resolution_choice, None);
        assert_eq!(s.dpi_choice, None);
        assert!(s.notice.is_empty());
    }

    #[test]
    fn smoke_all_three_views_render_on_bare_handle() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let (handle, _outgoing, _replies) = bare_handle();
        let mut state = DisplayUiState::default();
        let out = run_view(&ctx, vec![], |ui| {
            let a = show_screen_picker(ui, &handle, &mut state, None, None).is_some();
            let b = show_display_settings(ui, &handle, &mut state).is_some();
            let c = show_camera_controls(ui, &handle, &mut state).is_some();
            (a || b || c).then_some(())
        });
        assert_eq!(out.action, None);
        assert!(out.has_label("被控端未报告可用屏幕"));
        assert!(out.has_label("被控端未报告摄像头"));
        assert_eq!(state.selected_screen, -1);
        assert_eq!(state.camera_id, -1);
    }

    #[test]
    fn screen_picker_emits_watch_pip_toggle_and_camera_actions() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let (handle, _outgoing, _replies) = ready_handle();
        let mut state = DisplayUiState::default();

        let base = run_view(&ctx, vec![], |ui| {
            show_screen_picker(ui, &handle, &mut state, Some(10), None)
        });
        assert!(base.has_label("主屏") && base.has_label("当前"));

        let p0 = base.center("观看", 0);
        let got = run_view(&ctx, tap(p0), |ui| {
            show_screen_picker(ui, &handle, &mut state, Some(10), None)
        });
        assert_eq!(
            got.action,
            Some(ScreenPickerAction::WatchScreen {
                screen_id: 10,
                pip: false
            })
        );

        let p1 = base.center("小窗", 1);
        let got = run_view(&ctx, tap(p1), |ui| {
            show_screen_picker(ui, &handle, &mut state, Some(10), None)
        });
        assert_eq!(
            got.action,
            Some(ScreenPickerAction::WatchScreen {
                screen_id: 11,
                pip: true
            })
        );

        let pip_base = run_view(&ctx, vec![], |ui| {
            show_screen_picker(ui, &handle, &mut state, Some(10), Some(11))
        });
        let pc = pip_base.center("关小窗", 0);
        let got = run_view(&ctx, tap(pc), |ui| {
            show_screen_picker(ui, &handle, &mut state, Some(10), Some(11))
        });
        assert_eq!(got.action, Some(ScreenPickerAction::TogglePipScreen(11)));

        let c0 = base.center("观看摄像头", 0);
        let got = run_view(&ctx, tap(c0), |ui| {
            show_screen_picker(ui, &handle, &mut state, Some(10), None)
        });
        assert_eq!(
            got.action,
            Some(ScreenPickerAction::OpenCamera { camera_id: 20 })
        );
    }

    #[test]
    fn screen_picker_falls_back_to_camera_screens_without_duplicating() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let (handle, _outgoing, _replies) = bare_handle();
        handle
            .handle_protocol_message(&wire::push(wire::SessionBody::Displays(wire::Displays {
                revision: 1,
                active: 20,
                displays: vec![wire_display(
                    20,
                    "USB Cam",
                    DisplayKind::Camera,
                    640,
                    480,
                    0,
                    &[],
                    None,
                )],
            })))
            .unwrap();
        assert!(handle.cameras().is_empty());
        let mut state = DisplayUiState::default();
        let base = run_view(&ctx, vec![], |ui| {
            show_screen_picker(ui, &handle, &mut state, None, None)
        });
        assert!(!base.has_label("被控端未报告摄像头"));
        let pos = base.center("观看摄像头", 0);
        let got = run_view(&ctx, tap(pos), |ui| {
            show_screen_picker(ui, &handle, &mut state, None, None)
        });
        assert_eq!(
            got.action,
            Some(ScreenPickerAction::OpenCamera { camera_id: 20 })
        );
    }

    fn tap_display_label(
        ctx: &egui::Context,
        handle: &StreamControlHandle,
        state: &mut DisplayUiState,
        label: &str,
        nth: usize,
    ) -> Option<DisplaySettingsAction> {
        // Render an idle frame first so positions and dynamic labels come from
        // the current state, not a stale frame captured before a chip click.
        let settled = run_view(ctx, vec![], |ui| show_display_settings(ui, handle, state));
        let pos = settled.center(label, nth);
        run_view(ctx, tap(pos), |ui| show_display_settings(ui, handle, state)).action
    }

    #[test]
    fn display_settings_emit_direct_apply_dpi_cancel_and_topology() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let (handle, mut outgoing, _replies) = ready_handle();
        let snap = handle.snapshot();
        assert!(
            snap.ready,
            "handle should be ready: waiting_for={:?}",
            snap.waiting_for
        );
        assert!(
            snap.display_settings_supported,
            "display settings should be supported"
        );
        assert!(
            snap.dpi_settings_supported,
            "dpi settings should be supported"
        );

        let mut state = DisplayUiState::default();
        let _ = run_view(&ctx, vec![], |ui| {
            show_display_settings(ui, &handle, &mut state)
        });
        assert_eq!(state.selected_screen, 10);

        // Pick a listed mode, apply, verify SetMode goes out and cancel appears.
        // Always tap positions from a freshly rendered idle frame: dynamic
        // sections (应用状态 etc.) and button labels change height/positions.
        assert_eq!(
            tap_display_label(&ctx, &handle, &mut state, "1280 × 720", 0),
            None
        );
        assert_eq!(
            state.resolution_choice,
            Some(DisplayResolution::Mode(RemoteDisplayMode {
                width: 1280,
                height: 720
            })),
        );
        let action = tap_display_label(&ctx, &handle, &mut state, "应用分辨率", 0)
            .expect("apply resolution action");
        assert_eq!(
            action,
            DisplaySettingsAction::Apply {
                screen_id: 10,
                request:
                    farwing_client_core::features::stream_control::display::DisplayChangeRequest {
                        resolution: state.resolution_choice,
                        dpi: None,
                    },
            }
        );
        crate::display_tools::apply_display_action(&handle, &action).unwrap();
        assert!(handle.display_change_pending(10));
        assert!(
            outgoing.try_recv().is_ok(),
            "expected Display session request"
        );

        let cancel = tap_display_label(&ctx, &handle, &mut state, "停止等待", 0);
        assert_eq!(
            cancel,
            Some(DisplaySettingsAction::CancelChange { screen_id: 10 })
        );
        crate::display_tools::apply_display_action(&handle, &cancel.unwrap()).unwrap();
        assert!(!handle.display_change_pending(10));

        // DPI only path.
        assert_eq!(
            tap_display_label(&ctx, &handle, &mut state, "150%", 0),
            None
        );
        assert_eq!(state.dpi_choice, Some(150));
        assert_eq!(
            tap_display_label(&ctx, &handle, &mut state, "应用 DPI", 0),
            Some(DisplaySettingsAction::Apply {
                screen_id: 10,
                request:
                    farwing_client_core::features::stream_control::display::DisplayChangeRequest {
                        resolution: None,
                        dpi: Some(150),
                    },
            })
        );

        // Unlisted Initial (`shows` is false on Physical 10: 3840×2160 is not in modes)
        // goes through super screen Topology Resolution, not Direct.
        assert_eq!(
            tap_display_label(&ctx, &handle, &mut state, "原始分辨率", 0),
            None
        );
        assert_eq!(state.resolution_choice, Some(DisplayResolution::Initial));
        let initial_plan = plan_display_request(
            10,
            handle
                .snapshot()
                .screens
                .iter()
                .find(|s| s.id == 10)
                .unwrap(),
            state.resolution_choice,
            None,
            handle.snapshot().topology_support.resolution_conversion,
        );
        assert!(matches!(initial_plan, DisplayRequestPlan::Topology(_)));
        let after_init = run_view(&ctx, vec![], |ui| {
            show_display_settings(ui, &handle, &mut state)
        });
        assert!(after_init.has_label("应用分辨率（超级屏）"));
        assert!(!after_init.labels.iter().any(|(t, _)| t == "应用分辨率"));
        let sup_apply = after_init.center("应用分辨率（超级屏）", 0);
        let topo_act = run_view(&ctx, tap(sup_apply), |ui| {
            show_display_settings(ui, &handle, &mut state)
        });
        assert_eq!(
            topo_act.action,
            Some(DisplaySettingsAction::ApplyTopology {
                origin: 10,
                action: DisplayTopologyAction::Resolution {
                    screen_id: 10,
                    choice: DisplayResolution::Initial,
                },
            })
        );

        // Switching back to a listed mode restores Direct label and Direct plan.
        assert_eq!(
            tap_display_label(&ctx, &handle, &mut state, "1920 × 1080", 0),
            None
        );
        assert_eq!(
            tap_display_label(&ctx, &handle, &mut state, "应用分辨率", 0),
            Some(DisplaySettingsAction::Apply {
                screen_id: 10,
                request:
                    farwing_client_core::features::stream_control::display::DisplayChangeRequest {
                        resolution: Some(DisplayResolution::Mode(RemoteDisplayMode {
                            width: 1920,
                            height: 1080
                        })),
                        dpi: None,
                    },
            }),
        );

        // Create virtual screen preset.
        assert_eq!(
            tap_display_label(&ctx, &handle, &mut state, "2560 × 1440", 0),
            None
        );
        assert_eq!((state.custom_width, state.custom_height), (2560, 1440));
        if handle.snapshot().topology_support.create {
            assert_eq!(
                tap_display_label(&ctx, &handle, &mut state, "创建虚拟屏幕", 0),
                Some(DisplaySettingsAction::ApplyTopology {
                    origin: 10,
                    action: DisplayTopologyAction::Create {
                        width: 2560,
                        height: 1440
                    },
                }),
            );
        }
    }

    #[test]
    fn camera_controls_emit_open_params_and_adjustments() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let (handle, _outgoing, _replies) = ready_handle();
        let mut state = DisplayUiState::default();

        let base = run_view(&ctx, vec![], |ui| {
            show_camera_controls(ui, &handle, &mut state)
        });
        assert_eq!(state.camera_id, 20);

        let open_pos = base.center("打开画面", 0);
        let open = run_view(&ctx, tap(open_pos), |ui| {
            show_camera_controls(ui, &handle, &mut state)
        });
        assert_eq!(open.action, Some(CameraAction::Open(20)));

        let reset_pos = base.center("恢复默认", 0);
        let reset = run_view(&ctx, tap(reset_pos), |ui| {
            show_camera_controls(ui, &handle, &mut state)
        });
        assert_eq!(
            reset.action,
            Some(CameraAction::SetParams {
                id: 20,
                params: None
            })
        );

        let more = base.center("+", 0);
        let adj = run_view(&ctx, tap(more), |ui| {
            show_camera_controls(ui, &handle, &mut state)
        });
        assert_eq!(
            adj.action,
            Some(CameraAction::Adjust {
                id: 20,
                control: Control::Brightness,
                value: 1,
                auto: false,
            })
        );

        let less = base.center("−", 0);
        let adj = run_view(&ctx, tap(less), |ui| {
            show_camera_controls(ui, &handle, &mut state)
        });
        assert_eq!(
            adj.action,
            Some(CameraAction::Adjust {
                id: 20,
                control: Control::Brightness,
                value: -1,
                auto: false,
            })
        );

        let auto_pos = base.center("自动", 0);
        let auto = run_view(&ctx, tap(auto_pos), |ui| {
            show_camera_controls(ui, &handle, &mut state)
        });
        assert_eq!(
            auto.action,
            Some(CameraAction::Adjust {
                id: 20,
                control: Control::Exposure,
                value: 5,
                auto: false,
            })
        );

        let mirror_pos = base.center("镜像", 0);
        let mirror = run_view(&ctx, tap(mirror_pos), |ui| {
            show_camera_controls(ui, &handle, &mut state)
        });
        match mirror.action {
            Some(CameraAction::SetParams {
                id: 20,
                params: Some(p),
            }) => assert!(p.orientation.mirror),
            other => panic!("expected mirror SetParams, got {other:?}"),
        }

        let rot_pos = base.center("90°", 0);
        let rot = run_view(&ctx, tap(rot_pos), |ui| {
            show_camera_controls(ui, &handle, &mut state)
        });
        match rot.action {
            Some(CameraAction::SetParams {
                id: 20,
                params: Some(p),
            }) => {
                assert_eq!(p.orientation.quarter_turns, 1);
            }
            other => panic!("expected rotation SetParams, got {other:?}"),
        }

        // Switch to second (unavailable) camera via chip.
        let chip_pos = base.center("会议摄像头", 0);
        let switched = run_view(&ctx, tap(chip_pos), |ui| {
            show_camera_controls(ui, &handle, &mut state)
        });
        assert_eq!(switched.action, None);
        assert_eq!(state.camera_id, 21);
        let open_pos2 = switched.center("打开画面", 0);
        let open2 = run_view(&ctx, tap(open_pos2), |ui| {
            show_camera_controls(ui, &handle, &mut state)
        });
        assert_eq!(
            open2.action, None,
            "unavailable camera open button is disabled"
        );
    }
}
