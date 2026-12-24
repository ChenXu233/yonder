//! The device list: the toolbar, the rows and the empty state, as the
//! desktop's `src/ui/device_list.rs` draws them, sized for a phone.
//!
//! A row shows the device's system mark on a tinted tile, its name with a
//! status dot, and one detail line. The row itself is the tap target; the
//! desktop's action buttons arrive with the transport phase.

use crate::ui::theme::pal;
use egui::{Align, Color32, Rect, RichText, Sense, Stroke, StrokeKind, vec2};
use std::sync::atomic::{AtomicBool, Ordering};

use super::controls::{self, card, chip, status_dot};
use super::icons::{self, Icon};
use super::theme::{self, ROW_HEIGHT, ROW_RADIUS, SECTION, SMALL, TILE_SIZE};
use crate::i18n::Lang;
use crate::i18n::devices::{DeviceListEmptyKind, devices_t, empty_body, empty_title};
use crate::login_strings::text_for;

/// Set once per frame by `ControllerApp::ui` from the app language so
/// `header`/`list` (whose signatures `pages.rs` owns) can localize the new
/// sign-out and offline-retry strings without changing call sites.
static UI_EN: AtomicBool = AtomicBool::new(false);

pub fn set_ui_english(en: bool) {
    UI_EN.store(en, Ordering::Relaxed);
}

fn ui_strings() -> &'static crate::login_strings::LoginStrings {
    text_for(crate::login_strings::UiLang::from_en_flag(
        UI_EN.load(Ordering::Relaxed),
    ))
}

/// The length of a server-issued device id, as the protocol crate defines it.
/// Restated here so the preview tool can build these rows without the
/// protocol crate.
const DEVICE_ID_LEN: usize = 16;

/// One device, as the list shows it.
#[derive(Clone, Debug, Default)]
pub struct DeviceRow {
    pub alias: String,
    /// `Windows`, `macOS`, `Linux`, `Android`, `iOS`, `Web` or `未知`.
    pub platform: String,
    /// `online` or `offline`.
    pub status: String,
    pub device_id: String,
    /// This installation: the row the account is signed in from.
    pub current: bool,
    /// A friend's device shared with this account.
    pub shared: bool,
    /// The version the device runs, when the server reports one.
    pub version: String,
    /// The owner of a shared device; empty on this account's own devices.
    pub owner: String,
}

/// What a list of rows asked for.
#[derive(Default)]
pub struct ListAction {
    /// The device tapped, by its id.
    pub open: Option<String>,
    pub refresh: bool,
    pub sign_out: bool,
    /// Exact outer rect of the refresh slot this frame (fixed in idle and busy).
    pub refresh_rect: Option<Rect>,
    /// Exact outer rect of the sign-out button this frame.
    pub logout_rect: Option<Rect>,
}

/// Fixed refresh slot width (both idle button with label and busy spinner).
pub const REFRESH_SLOT_WIDTH: f32 = 104.0;

fn ui_lang() -> Lang {
    Lang::from_en(UI_EN.load(Ordering::Relaxed))
}

/// Four empty-state classification (pure, host-testable).
pub fn classify_device_list_state(
    devices_empty: bool,
    online: bool,
    refreshing: bool,
    loaded_once: bool,
    has_error: bool,
) -> Option<DeviceListEmptyKind> {
    if !devices_empty {
        return None;
    }
    if refreshing && !loaded_once {
        return Some(DeviceListEmptyKind::Loading);
    }
    if !online {
        return Some(DeviceListEmptyKind::OfflineUncached);
    }
    if has_error {
        return Some(DeviceListEmptyKind::RequestFailed);
    }
    if !loaded_once || refreshing {
        return Some(DeviceListEmptyKind::Loading);
    }
    Some(DeviceListEmptyKind::EmptyAccount)
}

/// A disconnected presence link leaves the last report intact.
fn status_label(status: &str, server_online: bool) -> &'static str {
    crate::i18n::devices::status_label(crate::i18n::lang(), status, server_online)
}

/// Explicit-language status label for pure tests and callers passing `Lang`.
#[allow(dead_code)]
pub fn status_label_for(
    lang: crate::i18n::Lang,
    status: &str,
    server_online: bool,
) -> &'static str {
    crate::i18n::devices::status_label(lang, status, server_online)
}

fn device_status_dot(ui: &mut egui::Ui, device: &DeviceRow, server_online: bool) {
    let color = if server_online {
        controls::status_color(&device.status)
    } else {
        pal().muted
    };
    status_dot(ui, status_label(&device.status, server_online), color);
}

/// The wallpaper-like tile at the start of a row: a tinted panel with the
/// system's mark, and a small corner badge for a shared device.
fn paint_tile(ui: &mut egui::Ui, rect: Rect, row: &DeviceRow) {
    let colors = match row.platform.as_str() {
        "Android" => [Color32::from_rgb(22, 61, 58), Color32::from_rgb(35, 82, 75)],
        "macOS" | "iOS" => [
            Color32::from_rgb(48, 42, 76),
            Color32::from_rgb(81, 72, 115),
        ],
        _ => [
            Color32::from_rgb(25, 45, 74),
            Color32::from_rgb(41, 80, 113),
        ],
    };
    // The stand-in wallpaper is clipped to the tile, like the desktop's.
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 8.0, colors[0]);
    for i in 0..3 {
        painter.circle_stroke(
            rect.right_center() - vec2(rect.width() * 0.18, rect.height() * 0.2),
            rect.height() * (0.38 + i as f32 * 0.26),
            Stroke::new(rect.height() * 0.08, colors[1].gamma_multiply(0.6)),
        );
    }
    let icon = Rect::from_center_size(rect.center(), vec2(30.0, 30.0));
    icons::system_icon(&painter, icon, &row.platform);
    if row.shared {
        let badge = Rect::from_min_size(rect.right_bottom() - vec2(24.0, 24.0), vec2(20.0, 20.0));
        painter.rect_filled(badge, 6.0, pal().bg);
        icons::paint_icon(&painter, badge.shrink(3.0), Icon::User, pal().muted);
    }
}

/// One device row. Returns whether the row was tapped. `stale` marks a list
/// whose presence link is down: the statuses on screen are the last ones the
/// server reported, so the row shows them without claiming they are current.
pub fn row(ui: &mut egui::Ui, row: &DeviceRow, stale: bool) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &row.alias));
    if !ui.is_rect_visible(rect) {
        return response.clicked();
    }
    let pressed = response.is_pointer_button_down_on();
    let fill = if pressed { pal().hover } else { pal().surface };
    ui.painter().rect_filled(rect, ROW_RADIUS, fill);
    ui.painter().rect_stroke(
        rect,
        ROW_RADIUS,
        Stroke::new(
            if row.current { 1.5 } else { 1.0 },
            if row.current {
                pal().border_focus
            } else {
                pal().line
            },
        ),
        StrokeKind::Inside,
    );

    // Leave eleven body ems for the name, status and badge. On a small
    // phone the wallpaper can narrow to a square without shrinking the icon.
    let compact = rect.width() < 320.0;
    let inset = if compact { 10.0 } else { 14.0 };
    let tile_width =
        (rect.width() - 3.0 * inset - 11.0 * theme::BODY).clamp(TILE_SIZE.y, TILE_SIZE.x);
    let tile = Rect::from_min_size(
        egui::pos2(rect.left() + inset, rect.center().y - TILE_SIZE.y / 2.0),
        vec2(tile_width, TILE_SIZE.y),
    );
    paint_tile(ui, tile, row);

    // Two lines, centred on the row. Their height comes from the fonts the
    // device actually loads (the platform's CJK face on Android, another one
    // off device), so the block stays centred either way.
    let line_gap = 7.0;
    let lines = ui.fonts_mut(|fonts| {
        fonts.row_height(&egui::FontId::proportional(theme::BODY))
            + line_gap
            + fonts.row_height(&egui::FontId::proportional(SMALL))
    });
    let text_top = rect.center().y - lines / 2.0;
    let text_left = tile.right() + inset;
    let text_right = rect.right() - inset;
    let mut text = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                egui::pos2(text_left, text_top),
                egui::pos2(text_right, text_top + lines),
            ))
            .layout(egui::Layout::top_down(Align::Min)),
    );
    // Labels only: the theme reserves 46 px of interact size for the controls
    // a finger has to hit, and `horizontal` hands that height to a run of text
    // as well. Measured that way the two lines grew past the row, and the
    // detail line was painted outside the card's bottom edge.
    text.spacing_mut().interact_size.y = 0.0;
    text.spacing_mut().item_spacing.y = line_gap;
    text.horizontal(|ui| {
        let gap = if compact { 6.0 } else { 8.0 };
        ui.spacing_mut().item_spacing.x = gap;
        let badges = |ui: &mut egui::Ui| {
            device_status_dot(ui, row, !stale);
            if row.current {
                chip(
                    ui,
                    crate::i18n::devices::devices_t(crate::i18n::lang()).current_badge,
                    pal().accent_light,
                );
            }
        };
        // Measure the same widgets with the installed font. A short name
        // uses only its own width, so the dot still follows it immediately.
        let mut measure = ui.new_child(egui::UiBuilder::new().sizing_pass().invisible());
        badges(&mut measure);
        let alias_width = (ui.available_width() - measure.min_size().x - gap).max(1.0);
        ui.allocate_ui(vec2(alias_width, 0.0), |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(&row.alias)
                        .strong()
                        .family(theme::bold_family_for(ui.ctx())),
                )
                .truncate(),
            )
            .on_hover_text(&row.alias);
        });
        badges(ui);
    });
    let detail = if row.version.is_empty() {
        format!("{} · {}", row.platform, short_id(&row.device_id))
    } else {
        format!(
            "{} · {} · {}",
            row.platform,
            row.version,
            short_id(&row.device_id)
        )
    };
    text.add(egui::Label::new(RichText::new(detail).size(SMALL).color(pal().muted)).truncate());
    response.clicked()
}

/// A device id for a row's detail line: the server's 16-character ids read in
/// groups of four, the way the desktop writes them, so two devices never look
/// alike at a glance. Longer ids keep their head and tail.
pub fn short_id(id: &str) -> String {
    if id.len() == DEVICE_ID_LEN && id.is_ascii() {
        return id
            .as_bytes()
            .chunks(4)
            .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
            .collect::<Vec<_>>()
            .join(" ");
    }
    let chars: Vec<char> = id.chars().collect();
    if chars.len() <= 20 {
        return id.to_owned();
    }
    let head: String = chars[..10].iter().collect();
    let tail: String = chars[chars.len() - 8..].iter().collect();
    format!("{head}…{tail}")
}

/// The page's fixed header: the title with its count, the refresh and sign-out
/// actions, and this installation's link to the server.
///
/// It sits above the scroll area so the toolbar stays reachable however far the
/// list is scrolled: on a phone the title used to leave the screen after two
/// devices.
pub fn header(
    ui: &mut egui::Ui,
    count: usize,
    online: bool,
    refreshing: bool,
    status: &str,
) -> ListAction {
    let mut action = ListAction::default();
    let s = ui_strings();

    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 48.0),
        egui::Layout::right_to_left(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            // Fixed refresh slot with visible short text: outer rect never changes
            // between idle and busy, and never squeezes the sign-out label.
            let (refresh_rect, refresh_resp) =
                ui.allocate_exact_size(vec2(REFRESH_SLOT_WIDTH, 48.0), Sense::click());
            let refresh_text = devices_t(ui_lang()).refresh;
            refresh_resp.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    true,
                    if refreshing {
                        s.refresh_busy_tooltip.to_owned()
                    } else {
                        refresh_text.to_owned()
                    },
                )
            });
            if ui.is_rect_visible(refresh_rect) {
                let p = ui.painter();
                p.rect_filled(
                    refresh_rect,
                    8.0,
                    if refresh_resp.hovered() {
                        pal().hover
                    } else {
                        pal().surface
                    },
                );
                p.rect_stroke(
                    refresh_rect,
                    8.0,
                    Stroke::new(1.0, pal().line),
                    StrokeKind::Inside,
                );
                if refreshing {
                    egui::Spinner::new()
                        .size(20.0)
                        .color(pal().muted)
                        .paint_at(ui, refresh_rect.shrink(14.0));
                } else {
                    icons::paint_icon(
                        &p,
                        Rect::from_center_size(
                            egui::pos2(refresh_rect.left() + 22.0, refresh_rect.center().y),
                            vec2(20.0, 20.0),
                        ),
                        Icon::Refresh,
                        pal().text,
                    );
                    let galley = p.layout_no_wrap(
                        refresh_text.to_owned(),
                        egui::FontId::proportional(theme::SMALL),
                        pal().text,
                    );
                    p.galley(
                        egui::pos2(
                            refresh_rect.left() + 38.0,
                            refresh_rect.center().y - galley.size().y * 0.5,
                        ),
                        galley,
                        pal().text,
                    );
                }
            }
            action.refresh_rect = Some(refresh_resp.rect);
            if !refreshing && refresh_resp.clicked() {
                action.refresh = true;
            }
            // Visible text sign-out button, fixed 88x48 >=72x48dp.
            let logout_resp = controls::sized_button(ui, s.logout_header_label, vec2(88.0, 48.0));
            action.logout_rect = Some(logout_resp.rect);
            if logout_resp.clicked() {
                action.sign_out = true;
            }
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                ui.label(
                    RichText::new(crate::i18n::devices::devices_t(crate::i18n::lang()).page_title)
                        .size(theme::TITLE)
                        .strong()
                        .family(theme::bold_family_for(ui.ctx())),
                );
                ui.label(
                    RichText::new(count.to_string())
                        .size(SMALL)
                        .color(pal().muted),
                );
            });
        },
    );
    ui.add_space(4.0);

    // The presence line: this installation's link to the server. When the
    // link is down the statuses below are the last ones the server sent, which
    // the line says in the same breath instead of in a sentence of its own.
    ui.horizontal(|ui| {
        status_dot(
            ui,
            if online {
                crate::i18n::devices::devices_t(crate::i18n::lang()).connected_server
            } else {
                crate::i18n::devices::devices_t(crate::i18n::lang()).disconnected_stale
            },
            if online { pal().green } else { pal().muted },
        );
        if !status.is_empty() {
            ui.label(RichText::new("·").size(SMALL).color(pal().muted));
            ui.add(
                egui::Label::new(RichText::new(status).size(SMALL).color(pal().muted)).truncate(),
            );
        }
    });
    ui.add_space(10.0);
    action
}

/// The scrolling part of the list page: the error banner, then one row per
/// device, or one of four distinct empty states.
pub fn list(ui: &mut egui::Ui, devices: &[DeviceRow], online: bool, error: &str) -> ListAction {
    list_with_options(ui, devices, online, error, false, true, "")
}

pub fn list_with_options(
    ui: &mut egui::Ui,
    devices: &[DeviceRow],
    online: bool,
    error: &str,
    refreshing: bool,
    loaded_once: bool,
    last_synced_text: &str,
) -> ListAction {
    let mut action = ListAction::default();
    let s = ui_strings();
    let lang = ui_lang();
    let dt = devices_t(lang);

    if !online && !devices.is_empty() {
        // Offline cached mode: say why rows are stale and give an explicit
        // retry entry (>=48dp), instead of only a banner or a wrong empty hint.
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 10.0;
            if !last_synced_text.is_empty() {
                let synced_line = (s.offline_cached_banner)(last_synced_text);
                ui.add(
                    egui::Label::new(RichText::new(synced_line).size(SMALL).color(pal().text))
                        .wrap(),
                );
                let count_line = if ui_lang().is_zh() {
                    crate::i18n::devices::fmt_cached_device_count(
                        crate::i18n::lang(),
                        devices.len(),
                    )
                } else {
                    format!("{} cached devices", devices.len())
                };
                ui.label(RichText::new(count_line).size(SMALL).color(pal().muted));
            }
            let reason = if error.is_empty() {
                s.offline_cached_fallback
            } else {
                error
            };
            ui.add(egui::Label::new(RichText::new(reason).size(SMALL).color(pal().amber)).wrap());
            if controls::sized_button(ui, s.offline_retry_button, vec2(ui.available_width(), 48.0))
                .clicked()
            {
                action.refresh = true;
            }
        });
        ui.add_space(10.0);
    } else if online && !error.is_empty() && !devices.is_empty() {
        controls::banner(ui, Icon::Alert, error, pal().red);
        ui.add_space(10.0);
    }

    if devices.is_empty() {
        if let Some(kind) =
            classify_device_list_state(true, online, refreshing, loaded_once, !error.is_empty())
        {
            match kind {
                DeviceListEmptyKind::Loading => {
                    card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 10.0;
                        ui.vertical_centered(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
                            egui::Spinner::new()
                                .size(26.0)
                                .color(pal().accent_light)
                                .paint_at(ui, r.shrink(8.0));
                            ui.add_space(8.0);
                            ui.label(RichText::new(empty_title(lang, kind)).color(pal().text));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(empty_body(lang, kind))
                                        .size(SMALL)
                                        .color(pal().muted),
                                )
                                .wrap(),
                            );
                        });
                    });
                }
                DeviceListEmptyKind::OfflineUncached => {
                    card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 10.0;
                        ui.label(RichText::new(s.offline_empty_title).color(pal().text));
                        ui.add(
                            egui::Label::new(
                                RichText::new(empty_body(lang, kind))
                                    .size(SMALL)
                                    .color(pal().muted),
                            )
                            .wrap(),
                        );
                        if controls::sized_button(
                            ui,
                            s.offline_retry_button,
                            vec2(ui.available_width(), 48.0),
                        )
                        .clicked()
                        {
                            action.refresh = true;
                        }
                    });
                }
                DeviceListEmptyKind::RequestFailed => {
                    card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 10.0;
                        ui.label(RichText::new(empty_title(lang, kind)).color(pal().text));
                        ui.add(
                            egui::Label::new(
                                RichText::new(if error.is_empty() {
                                    empty_body(lang, kind).to_owned()
                                } else {
                                    error.to_owned()
                                })
                                .size(SMALL)
                                .color(pal().amber),
                            )
                            .wrap(),
                        );
                        if controls::sized_button(ui, dt.retry, vec2(ui.available_width(), 48.0))
                            .clicked()
                        {
                            action.refresh = true;
                        }
                    });
                }
                DeviceListEmptyKind::EmptyAccount => {
                    controls::empty_state(
                        ui,
                        Icon::Monitor,
                        empty_title(lang, kind),
                        empty_body(lang, kind),
                    );
                }
            }
        }
        return action;
    }

    for device in devices {
        if row(ui, device, !online) {
            action.open = Some(device.device_id.clone());
        }
        ui.add_space(8.0);
    }
    action
}

/// What the detail page's header asked for.
#[derive(Default)]
pub struct DetailAction {
    pub back: bool,
    /// Reload the device list so the facts on this page are current.
    pub refresh: bool,
}

/// What the detail page's body asked for.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct DetailPage {
    /// Start watching this device: the picture only, no keyboard or mouse.
    pub watch: bool,
    /// Connect and take the keyboard and mouse control of this device.
    pub control: bool,
    /// Open this device's viewing settings.
    pub settings: bool,
    /// Open the in-session file manager for this device.
    pub files: bool,
}

/// The detail page's fixed header: back on the left, where a thumb rests, and
/// the refresh action on the right.
pub fn detail_header(ui: &mut egui::Ui, refreshing: bool) -> DetailAction {
    let mut action = DetailAction::default();
    let dt = devices_t(ui_lang());
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 48.0),
        egui::Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if controls::back_button(ui, dt.back).clicked() {
                action.back = true;
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let (r, resp) =
                    ui.allocate_exact_size(vec2(REFRESH_SLOT_WIDTH, 48.0), Sense::click());
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        true,
                        if refreshing {
                            dt.refresh_busy_tooltip
                        } else {
                            dt.refresh_tooltip
                        },
                    )
                });
                if ui.is_rect_visible(r) {
                    let p = ui.painter();
                    p.rect_filled(
                        r,
                        8.0,
                        if resp.hovered() && !refreshing {
                            pal().hover
                        } else {
                            pal().surface
                        },
                    );
                    p.rect_stroke(r, 8.0, Stroke::new(1.0, pal().line), StrokeKind::Inside);
                    if refreshing {
                        egui::Spinner::new()
                            .size(20.0)
                            .color(pal().muted)
                            .paint_at(ui, r.shrink(14.0));
                    } else {
                        icons::paint_icon(
                            &p,
                            Rect::from_center_size(
                                egui::pos2(r.left() + 22.0, r.center().y),
                                vec2(20.0, 20.0),
                            ),
                            Icon::Refresh,
                            pal().text,
                        );
                        let galley = p.layout_no_wrap(
                            dt.refresh.to_owned(),
                            egui::FontId::proportional(theme::SMALL),
                            pal().text,
                        );
                        p.galley(
                            egui::pos2(r.left() + 38.0, r.center().y - galley.size().y * 0.5),
                            galley,
                            pal().text,
                        );
                    }
                }
                if !refreshing && resp.clicked() {
                    action.refresh = true;
                }
            });
        },
    );
    ui.add_space(4.0);
    action
}

/// The reason neither connection mode can start, shared with the caller.
pub fn connection_blocked(
    device: &DeviceRow,
    server_online: bool,
    connecting: bool,
) -> Option<&'static str> {
    if device.current {
        Some(crate::i18n::devices::devices_t(crate::i18n::lang()).blocked_self)
    } else if !server_online {
        Some(crate::i18n::devices::devices_t(crate::i18n::lang()).blocked_server_offline)
    } else if connecting {
        Some(crate::i18n::devices::devices_t(crate::i18n::lang()).connecting)
    } else {
        match device.status.as_str() {
            "online" => None,
            "offline" => Some(crate::i18n::devices::devices_t(crate::i18n::lang()).blocked_offline),
            _ => Some(crate::i18n::devices::devices_t(crate::i18n::lang()).blocked_status_unknown),
        }
    }
}

/// A device's page: the facts, then the two ways the device can be used —
/// watch it or control it — and its viewing settings. The two uses are
/// separate connections; the viewer does not switch between them.
pub fn detail_body(
    ui: &mut egui::Ui,
    device: &DeviceRow,
    online: bool,
    list_error: &str,
    session_status: &str,
    connecting: bool,
) -> DetailPage {
    let mut page = DetailPage::default();
    if !list_error.is_empty() {
        controls::banner(ui, Icon::Alert, list_error, pal().red);
        ui.add_space(10.0);
    }
    hero(ui, device, online);
    ui.add_space(14.0);
    facts(ui, device, online);
    ui.add_space(14.0);
    let blocked = connection_blocked(device, online, connecting);
    if let Some(reason) = blocked {
        ui.add(egui::Label::new(RichText::new(reason).size(SMALL).color(pal().muted)).wrap());
    }
    if !device.current {
        // Both modes need a live host. Viewing settings are local.
        ui.add_enabled_ui(blocked.is_none(), |ui| {
            ui.columns_const(|[control, watch]| {
                page.control = controls::submit_row(
                    control,
                    crate::i18n::devices::devices_t(crate::i18n::lang()).control,
                    false,
                    true,
                )
                .clicked();
                page.watch = controls::secondary_row(
                    watch,
                    crate::i18n::devices::devices_t(crate::i18n::lang()).watch,
                )
                .clicked();
            });
        });
        ui.add_space(8.0);
        if controls::secondary_row(
            ui,
            crate::i18n::devices::devices_t(crate::i18n::lang()).watch_settings,
        )
        .clicked()
        {
            page.settings = true;
        }
        ui.add_space(8.0);
        ui.add_enabled_ui(blocked.is_none(), |ui| {
            if controls::secondary_row(
                ui,
                crate::i18n::devices::devices_t(crate::i18n::lang()).file_transfer,
            )
            .clicked()
            {
                page.files = true;
            }
        });
    }
    if !session_status.is_empty() && blocked != Some(session_status) {
        ui.add_space(10.0);
        ui.add(
            egui::Label::new(RichText::new(session_status).size(SMALL).color(pal().muted)).wrap(),
        );
    }
    page
}

/// The card at the top of the detail page: the same tile the row shows, the
/// name, the status badge and one summary line. It sizes itself to its
/// contents, so a long alias or a long owner name cannot push the summary
/// under the card's edge.
fn hero(ui: &mut egui::Ui, device: &DeviceRow, online: bool) {
    card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        // `horizontal` sizes itself to its tallest child and centres the rest,
        // so the tile sits level with the three lines of text beside it.
        ui.horizontal(|ui| {
            let tile_size = vec2(112.0, 62.0);
            let (tile, _) = ui.allocate_exact_size(tile_size, Sense::hover());
            paint_tile(ui, tile, device);
            ui.add_space(4.0);
            ui.vertical(|ui| {
                // Labels only: the default 46 px interact size would space the
                // three lines a finger apart instead of a line apart.
                ui.spacing_mut().interact_size.y = 0.0;
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.add(
                    egui::Label::new(
                        RichText::new(&device.alias)
                            .size(SECTION)
                            .strong()
                            .family(theme::bold_family_for(ui.ctx())),
                    )
                    .truncate(),
                )
                .on_hover_text(&device.alias);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    device_status_dot(ui, device, online);
                    if device.current {
                        chip(
                            ui,
                            crate::i18n::devices::devices_t(crate::i18n::lang()).current_badge,
                            pal().accent_light,
                        );
                    }
                    if device.shared && !device.owner.is_empty() {
                        chip(ui, &device.owner, pal().amber);
                    }
                });
                let summary = if device.version.is_empty() {
                    device.platform.clone()
                } else {
                    format!("{} · {}", device.platform, device.version)
                };
                ui.add(
                    egui::Label::new(RichText::new(summary).size(SMALL).color(pal().muted))
                        .truncate(),
                );
            });
        });
    });
}

/// The facts, as label/value lines. The device id gets its own row in a
/// monospace face and wraps: it is the one value someone reads character by
/// character when comparing two machines.
fn facts(ui: &mut egui::Ui, device: &DeviceRow, online: bool) {
    card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        controls::detail_row(
            ui,
            crate::i18n::devices::devices_t(crate::i18n::lang()).system_label,
            if device.platform.is_empty() {
                crate::i18n::devices::devices_t(crate::i18n::lang()).unknown
            } else {
                &device.platform
            },
        );
        controls::detail_row(
            ui,
            crate::i18n::devices::devices_t(crate::i18n::lang()).status_label,
            status_label(&device.status, online),
        );
        if !device.version.is_empty() {
            controls::detail_row(
                ui,
                crate::i18n::devices::devices_t(crate::i18n::lang()).version,
                &device.version,
            );
        }
        if device.shared && !device.owner.is_empty() {
            controls::detail_row(
                ui,
                crate::i18n::devices::devices_t(crate::i18n::lang()).owner_account,
                &device.owner,
            );
        }
        controls::id_row(
            ui,
            crate::i18n::devices::devices_t(crate::i18n::lang()).device_id,
            &device.device_id,
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::{Shape, TextShape};
    use egui::{Event, FullOutput, PointerButton};

    fn frame(
        ctx: &egui::Context,
        events: Vec<Event>,
        draw: impl FnMut(&mut egui::Ui),
    ) -> FullOutput {
        frame_at(ctx, vec2(411.0, 891.0), events, draw)
    }

    fn frame_at(
        ctx: &egui::Context,
        size: egui::Vec2,
        events: Vec<Event>,
        mut draw: impl FnMut(&mut egui::Ui),
    ) -> FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, &mut draw);
        });
        // Tests do not upload textures. Clear the delta before dropping it.
        output.textures_delta.clear();
        output
    }

    fn text_shape<'a>(output: &'a FullOutput, wanted: &str) -> Option<&'a TextShape> {
        fn find<'a>(shape: &'a Shape, wanted: &str) -> Option<&'a TextShape> {
            match shape {
                Shape::Text(text) if text.galley.job.text == wanted => Some(text),
                Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, wanted)),
                _ => None,
            }
        }
        output
            .shapes
            .iter()
            .find_map(|clipped| find(&clipped.shape, wanted))
    }

    fn text_rect(output: &FullOutput, wanted: &str) -> Option<Rect> {
        let text = text_shape(output, wanted)?;
        Some(Rect::from_min_size(text.pos, text.galley.size()))
    }

    #[test]
    fn both_connection_buttons_require_a_reachable_device() {
        for (status, server_online, connecting, reason) in [
            ("online", true, false, None),
            (
                "online",
                false,
                false,
                Some("服务器未连接，暂时无法观看或控制。"),
            ),
            (
                "offline",
                true,
                false,
                Some("设备离线，暂时无法观看或控制。"),
            ),
            ("unknown", true, false, Some("设备状态未知，请刷新后重试。")),
            ("online", true, true, Some("正在连接…")),
        ] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let device = DeviceRow {
                alias: "Workstation".to_owned(),
                status: status.to_owned(),
                ..Default::default()
            };
            assert_eq!(
                connection_blocked(&device, server_online, connecting),
                reason
            );
            let tick = |events| {
                let mut page = DetailPage::default();
                let output = frame(&ctx, events, |ui| {
                    page = detail_body(ui, &device, server_online, "", "", connecting);
                });
                (page, output)
            };
            // Lay out first. The reason can move both buttons down a line.
            tick(vec![]);
            let (_, output) = tick(vec![]);
            if let Some(message) = reason {
                assert!(text_rect(&output, message).is_some(), "missing {message}");
            }
            let click = |label: &str| {
                let pos = text_rect(&output, label)
                    .unwrap_or_else(|| panic!("missing button {label}"))
                    .center();
                let button = |pressed| Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                let (down, _) = tick(vec![Event::PointerMoved(pos), button(true)]);
                assert_eq!(down, DetailPage::default());
                tick(vec![button(false)]).0
            };
            let enabled = reason.is_none();
            assert_eq!(
                click("控制"),
                DetailPage {
                    control: enabled,
                    ..Default::default()
                },
                "{reason:?}"
            );
            assert_eq!(
                click("观看"),
                DetailPage {
                    watch: enabled,
                    ..Default::default()
                },
                "{reason:?}"
            );
            assert_eq!(
                click("观看设置"),
                DetailPage {
                    settings: true,
                    ..Default::default()
                },
                "{reason:?}"
            );
        }
    }

    #[test]
    fn this_device_has_no_connection_buttons() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let device = DeviceRow {
            current: true,
            status: "online".to_owned(),
            ..Default::default()
        };
        let reason = connection_blocked(&device, true, false).expect("cannot connect to self");
        let draw = |ui: &mut egui::Ui| {
            assert_eq!(
                detail_body(ui, &device, true, "", "", false),
                DetailPage::default()
            );
        };
        frame(&ctx, vec![], draw);
        let output = frame(&ctx, vec![], draw);
        assert!(text_rect(&output, reason).is_some());
        assert!(text_rect(&output, "控制").is_none());
        assert!(text_rect(&output, "观看").is_none());
    }

    #[test]
    fn stale_rows_show_the_last_report() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        for (status, expected) in [
            ("online", "上次在线"),
            ("offline", "上次离线"),
            ("", "状态未知"),
        ] {
            let device = DeviceRow {
                status: status.to_owned(),
                ..Default::default()
            };
            let draw = |ui: &mut egui::Ui| {
                row(ui, &device, true);
            };
            frame(&ctx, vec![], draw);
            let output = frame(&ctx, vec![], draw);
            assert!(text_rect(&output, expected).is_some(), "missing {expected}");
            assert!(text_rect(&output, "在线").is_none());
            assert!(text_rect(&output, "离线").is_none());
        }
    }

    #[test]
    fn narrow_rows_keep_status_and_current_badge_inside_the_card() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let size = vec2(320.0, 640.0);
        let long = "Workstation with a name wider than the entire phone screen";
        for stale in [false, true] {
            for (alias, current) in [("Pixel 8", true), (long, true), (long, false)] {
                let device = DeviceRow {
                    alias: alias.to_owned(),
                    platform: "Android".to_owned(),
                    status: "online".to_owned(),
                    version: "0.1.0-preview.20261215".to_owned(),
                    device_id: "lztcza37enak3u76".to_owned(),
                    current,
                    ..Default::default()
                };
                let mut card = Rect::NOTHING;
                let mut draw = |ui: &mut egui::Ui| {
                    card = Rect::from_min_size(
                        ui.cursor().min,
                        vec2(ui.available_width(), ROW_HEIGHT),
                    );
                    row(ui, &device, stale);
                };
                frame_at(&ctx, size, vec![], &mut draw);
                let output = frame_at(&ctx, size, vec![], draw);
                let inside = card.shrink(8.0);
                let check = |label: &str, elided: bool| {
                    let text =
                        text_shape(&output, label).unwrap_or_else(|| panic!("missing {label}"));
                    assert_eq!(text.galley.elided, elided, "{label}");
                    assert_eq!(text.galley.rows.len(), 1, "{label}");
                    let rect = Rect::from_min_size(text.pos, text.galley.size());
                    assert!(
                        inside.contains_rect(rect),
                        "{label} {rect:?} outside {inside:?}"
                    );
                    rect
                };
                let name = check(alias, alias == long);
                let status = check(if stale { "上次在线" } else { "在线" }, false);
                assert!(
                    name.right() + 8.0 <= status.left(),
                    "leave room for the dot"
                );
                if current {
                    let badge = check("本机", false).expand2(vec2(8.0, 4.0));
                    assert!(status.right() < badge.left() && inside.contains_rect(badge));
                }
                let detail = check(
                    "Android · 0.1.0-preview.20261215 · lztc za37 enak 3u76",
                    true,
                );
                assert!(detail.top() > name.bottom());
            }
        }
    }

    /// The row's detail line has to end inside the row.
    ///
    /// The theme keeps 46 px of interact size for the controls a finger has to
    /// hit, and a run of text laid out with `horizontal` inherits that height.
    /// Measured so, a row's two lines came out taller than the row, and the
    /// detail line was painted across the card's bottom edge. This lays a row
    /// out and asks the text shapes where they ended up.
    #[test]
    fn the_detail_line_stays_inside_the_row() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let device = DeviceRow {
            alias: "Pixel 8".to_owned(),
            platform: "Android".to_owned(),
            status: "online".to_owned(),
            device_id: "7a3f9c2e14b8d05f".to_owned(),
            current: true,
            ..DeviceRow::default()
        };
        let mut row_top = f32::NAN;
        let mut draw = |ui: &mut egui::Ui| {
            row_top = ui.cursor().top();
            row(ui, &device, false);
        };
        frame(&ctx, vec![], &mut draw);
        let output = frame(&ctx, vec![], draw);
        let detail = format!("Android · {}", short_id(&device.device_id));
        let detail_bottom = text_rect(&output, &detail)
            .expect("the detail line was drawn")
            .bottom();
        let row_bottom = row_top + ROW_HEIGHT;
        assert!(
            detail_bottom <= row_bottom - 8.0,
            "the detail line ends at {detail_bottom}, within {:.1} px of the row \
             that ends at {row_bottom}: a row keeps a margin under its last line",
            row_bottom - detail_bottom,
        );
    }
}

#[cfg(test)]
mod offline_header_tests {
    use super::*;
    use crate::login_strings::{UiLang, text_for};
    use egui::epaint::Shape;
    use egui::{Event, FullOutput, PointerButton};
    use std::sync::Mutex;

    static SERIAL: Mutex<()> = Mutex::new(());

    fn draw(ctx: &egui::Context, mut f: impl FnMut(&mut egui::Ui)) -> FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(411.0, 891.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, |ui| f(ui));
        });
        out.textures_delta.clear();
        out
    }

    fn find_text<'a>(shape: &'a Shape, label: &str) -> Option<&'a egui::epaint::TextShape> {
        match shape {
            Shape::Text(t) if t.galley.text() == label => Some(t),
            Shape::Vec(v) => v.iter().find_map(|s| find_text(s, label)),
            _ => None,
        }
    }

    fn text_rect(out: &FullOutput, label: &str) -> Option<Rect> {
        let t = out.shapes.iter().find_map(|c| find_text(&c.shape, label))?;
        Some(Rect::from_min_size(t.pos, t.galley.size()))
    }

    fn smallest_rect(shape: &Shape, point: egui::Pos2, best: &mut Option<Rect>) {
        match shape {
            Shape::Rect(r) if r.rect.contains(point) => {
                if best.is_none_or(|b| r.rect.area() < b.area()) {
                    *best = Some(r.rect);
                }
            }
            Shape::Vec(v) => {
                for s in v {
                    smallest_rect(s, point, best);
                }
            }
            _ => {}
        }
    }

    fn button_rect(out: &FullOutput, label: &str) -> Rect {
        let center = text_rect(out, label).expect("label drawn").center();
        let mut best = None;
        for c in &out.shapes {
            smallest_rect(&c.shape, center, &mut best);
        }
        best.expect("button background")
    }

    fn tap(
        ctx: &egui::Context,
        pos: egui::Pos2,
        mut f: impl FnMut(&mut egui::Ui) -> ListAction,
    ) -> ListAction {
        // Layout passes without events so positions settle before tapping.
        for _ in 0..2 {
            draw(ctx, |ui| {
                let _ = f(ui);
            });
        }
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let input = |events| egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(411.0, 891.0))),
            events,
            ..Default::default()
        };
        let mut last = ListAction::default();
        let mut out = ctx.run_ui(input(vec![Event::PointerMoved(pos), button(true)]), |ui| {
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, |ui| last = f(ui));
        });
        out.textures_delta.clear();
        out = ctx.run_ui(input(vec![button(false), Event::PointerGone]), |ui| {
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, |ui| last = f(ui));
        });
        out.textures_delta.clear();
        last
    }

    #[test]
    fn header_has_visible_sign_out_and_stable_refresh_slot() {
        let _guard = SERIAL.lock().unwrap();
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let s = text_for(UiLang::Zh);
        set_ui_english(false);

        let mut h1 = ListAction::default();
        draw(&ctx, |ui| {
            h1 = header(ui, 3, true, false, "已同步 3 台设备")
        });
        let out_idle = draw(&ctx, |ui| {
            let _ = header(ui, 3, true, false, "已同步 3 台设备");
        });
        let mut h2 = ListAction::default();
        draw(&ctx, |ui| h2 = header(ui, 3, true, true, "已同步 3 台设备"));
        let out_busy = draw(&ctx, |ui| {
            let _ = header(ui, 3, true, true, "已同步 3 台设备");
        });

        let title_idle = text_rect(&out_idle, "设备").unwrap();
        let title_busy = text_rect(&out_busy, "设备").unwrap();
        assert!(
            (title_idle.left() - title_busy.left()).abs() < 0.01,
            "refresh slot must not shift title"
        );

        let logout_rect = button_rect(&out_idle, s.logout_header_label);
        assert!(logout_rect.height() >= 48.0 - 0.01 && logout_rect.width() >= 72.0);
        let action = tap(&ctx, logout_rect.center(), |ui| {
            header(ui, 3, true, false, "")
        });
        assert!(action.sign_out, "visible sign-out button asks to sign out");
        assert!(!action.refresh);

        // English label also renders cleanly.
        set_ui_english(true);
        let out_en = draw(&ctx, |ui| {
            let _ = header(ui, 1, true, false, "");
        });
        assert!(text_rect(&out_en, "Sign out").is_some());
        set_ui_english(false);
    }

    #[test]
    fn offline_list_shows_reason_retry_and_stale_rows() {
        let _guard = SERIAL.lock().unwrap();
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let s = text_for(UiLang::Zh);
        set_ui_english(false);
        let rows = vec![DeviceRow {
            alias: "Desk".into(),
            platform: "Windows".into(),
            status: "online".into(),
            device_id: "lztcza37enak3u76".into(),
            ..Default::default()
        }];

        let out = draw(&ctx, |ui| {
            let _ = list(ui, &rows, false, "");
        });
        assert!(text_rect(&out, s.offline_cached_fallback).is_some());
        assert!(text_rect(&out, "上次在线").is_some());
        let retry = button_rect(&out, s.offline_retry_button);
        assert!(retry.height() >= 48.0 - 0.01);
        let action = tap(&ctx, retry.center(), |ui| list(ui, &rows, false, ""));
        assert!(action.refresh, "offline retry button requests refresh");

        // Offline without cached rows: offline-specific empty state, not "no devices yet".
        let empty_out = draw(&ctx, |ui| {
            let _ = list(ui, &[], false, "");
        });
        assert!(text_rect(&empty_out, s.offline_empty_title).is_some());
        assert!(text_rect(&empty_out, "还没有设备").is_none());
        assert!(text_rect(&empty_out, s.offline_retry_button).is_some());
    }
}
