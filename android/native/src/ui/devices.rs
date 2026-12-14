//! The device list: the toolbar, the rows and the empty state, as the
//! desktop's `src/ui/device_list.rs` draws them, sized for a phone.
//!
//! A row shows the device's system mark on a tinted tile, its name with a
//! status dot, and one detail line. The row itself is the tap target; the
//! desktop's action buttons arrive with the transport phase.

use egui::{Align, Color32, Rect, RichText, Sense, Stroke, StrokeKind, vec2};

use super::controls::{self, card, chip, status_dot};
use super::icons::{self, Icon};
use super::theme::{
    self, ACCENT, BG, CONTROL_HEIGHT, LINE, MUTED, ROW_HEIGHT, ROW_RADIUS, SECTION, SMALL, SURFACE,
    TILE_SIZE,
};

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
        painter.rect_filled(badge, 6.0, BG);
        icons::paint_icon(&painter, badge.shrink(3.0), Icon::User, MUTED);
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
    let fill = if pressed { theme::HOVER } else { SURFACE };
    ui.painter().rect_filled(rect, ROW_RADIUS, fill);
    ui.painter().rect_stroke(
        rect,
        ROW_RADIUS,
        Stroke::new(
            if row.current { 1.5 } else { 1.0 },
            if row.current {
                theme::BORDER_FOCUS
            } else {
                LINE
            },
        ),
        StrokeKind::Inside,
    );

    let tile = Rect::from_min_size(
        egui::pos2(rect.left() + 14.0, rect.center().y - TILE_SIZE.y / 2.0),
        TILE_SIZE,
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
    let text_left = tile.right() + 14.0;
    let text_right = rect.right() - 14.0;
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
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add(egui::Label::new(RichText::new(&row.alias).strong()).truncate())
            .on_hover_text(&row.alias);
        let online = controls::is_online(&row.status);
        status_dot(
            ui,
            if online { "在线" } else { "离线" },
            if stale {
                MUTED
            } else {
                controls::status_color(&row.status)
            },
        );
        if row.current {
            chip(ui, "本机", theme::ACCENT);
        }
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
    text.add(egui::Label::new(RichText::new(detail).size(SMALL).color(MUTED)).truncate());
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

    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), CONTROL_HEIGHT + 8.0),
        egui::Layout::right_to_left(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if refreshing {
                ui.add_sized(
                    [CONTROL_HEIGHT, CONTROL_HEIGHT],
                    egui::Spinner::new().size(18.0).color(MUTED),
                );
            } else if controls::icon_button(ui, Icon::Refresh, "刷新设备列表").clicked() {
                action.refresh = true;
            }
            if controls::icon_button(ui, Icon::Logout, "退出登录").clicked() {
                action.sign_out = true;
            }
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                ui.label(RichText::new("设备").size(theme::TITLE).strong());
                ui.label(RichText::new(count.to_string()).size(SMALL).color(MUTED));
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
                "已连接服务器"
            } else {
                "未连接 · 上次同步的状态"
            },
            if online { theme::GREEN } else { MUTED },
        );
        if !status.is_empty() {
            ui.label(RichText::new("·").size(SMALL).color(MUTED));
            ui.add(egui::Label::new(RichText::new(status).size(SMALL).color(MUTED)).truncate());
        }
    });
    ui.add_space(10.0);
    action
}

/// The scrolling part of the list page: the error banner, then one row per
/// device, or the empty state.
pub fn list(ui: &mut egui::Ui, devices: &[DeviceRow], online: bool, error: &str) -> ListAction {
    let mut action = ListAction::default();

    if !error.is_empty() {
        controls::banner(ui, Icon::Alert, error, theme::RED);
        ui.add_space(10.0);
    }

    if devices.is_empty() {
        controls::empty_state(
            ui,
            Icon::Monitor,
            "还没有设备",
            "登录后，这台账号下的设备会出现在这里。",
        );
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
}

/// The detail page's fixed header: back on the left, where a thumb rests, and
/// the refresh action on the right.
pub fn detail_header(ui: &mut egui::Ui, refreshing: bool) -> DetailAction {
    let mut action = DetailAction::default();
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), CONTROL_HEIGHT + 8.0),
        egui::Layout::left_to_right(Align::Center),
        |ui| {
            if controls::back_button(ui, "设备").clicked() {
                action.back = true;
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if refreshing {
                    ui.add_sized(
                        [CONTROL_HEIGHT, CONTROL_HEIGHT],
                        egui::Spinner::new().size(18.0).color(MUTED),
                    );
                } else if controls::icon_button(ui, Icon::Refresh, "刷新设备状态").clicked() {
                    action.refresh = true;
                }
            });
        },
    );
    ui.add_space(4.0);
    action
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
        controls::banner(ui, Icon::Alert, list_error, theme::RED);
        ui.add_space(10.0);
    }
    hero(ui, device, online);
    ui.add_space(14.0);
    facts(ui, device, online);
    ui.add_space(14.0);
    if !device.current {
        // Watching and controlling are separate uses of the device, so the
        // page offers both before a connection starts. Both need the device
        // to be reachable; the settings are local and stay reachable when it
        // is not, so a session can be set up before the host comes back.
        let gap = ui.spacing().item_spacing.x;
        let width = ((ui.available_width() - gap) / 2.0).max(1.0);
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                vec2(width, CONTROL_HEIGHT),
                egui::Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(width);
                    if controls::submit_row(ui, "控制", connecting, online).clicked() {
                        page.control = true;
                    }
                },
            );
            ui.allocate_ui_with_layout(
                vec2(width, CONTROL_HEIGHT),
                egui::Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(width);
                    if controls::secondary_row(ui, "观看").clicked() {
                        page.watch = true;
                    }
                },
            );
        });
        ui.add_space(8.0);
        if controls::secondary_row(ui, "观看设置").clicked() {
            page.settings = true;
        }
    } else {
        ui.add(
            egui::Label::new(
                RichText::new("本机不能观看或控制自己。")
                    .size(SMALL)
                    .color(MUTED),
            )
            .wrap(),
        );
    }
    if !session_status.is_empty() {
        ui.add_space(10.0);
        ui.add(egui::Label::new(RichText::new(session_status).size(SMALL).color(MUTED)).wrap());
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
                    egui::Label::new(RichText::new(&device.alias).size(SECTION).strong())
                        .truncate(),
                )
                .on_hover_text(&device.alias);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    controls::status_dot(
                        ui,
                        if controls::is_online(&device.status) {
                            "在线"
                        } else {
                            "离线"
                        },
                        if online {
                            controls::status_color(&device.status)
                        } else {
                            MUTED
                        },
                    );
                    if device.current {
                        chip(ui, "本机", ACCENT);
                    }
                    if device.shared && !device.owner.is_empty() {
                        chip(ui, &device.owner, theme::AMBER);
                    }
                });
                let summary = if device.version.is_empty() {
                    device.platform.clone()
                } else {
                    format!("{} · {}", device.platform, device.version)
                };
                ui.add(
                    egui::Label::new(RichText::new(summary).size(SMALL).color(MUTED)).truncate(),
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
            "系统",
            if device.platform.is_empty() {
                "未知"
            } else {
                &device.platform
            },
        );
        controls::detail_row(
            ui,
            "状态",
            match (controls::is_online(&device.status), online) {
                (true, true) => "在线",
                (true, false) => "在线（上次同步）",
                _ => "离线",
            },
        );
        if !device.version.is_empty() {
            controls::detail_row(ui, "版本", &device.version);
        }
        if device.shared && !device.owner.is_empty() {
            controls::detail_row(ui, "所属账号", &device.owner);
        }
        controls::id_row(ui, "设备 ID", &device.device_id);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::Shape;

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
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(411.0, 891.0))),
            ..Default::default()
        };
        let mut row_top = f32::NAN;
        let mut output = None;
        // Two passes: the fonts are laid out on the first, the shapes come back
        // on the second.
        for _ in 0..2 {
            let mut top = f32::NAN;
            let mut frame = ctx.run_ui(input.clone(), |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(18, 20)))
                    .show(ui, |ui| {
                        top = ui.cursor().top();
                        row(ui, &device, false);
                    });
            });
            row_top = top;
            // A test never uploads textures, and epaint panics on a delta
            // that is dropped unapplied. There is nothing to show here.
            frame.textures_delta.clear();
            output = Some(frame);
        }
        let output = output.expect("a frame");

        fn text_bottom(shape: &Shape, wanted: &str) -> Option<f32> {
            match shape {
                Shape::Text(text) if text.galley.job.text.starts_with(wanted) => {
                    Some(text.pos.y + text.galley.size().y)
                }
                Shape::Vec(shapes) => shapes.iter().find_map(|s| text_bottom(s, wanted)),
                _ => None,
            }
        }
        let detail_bottom = output
            .shapes
            .iter()
            .find_map(|clipped| text_bottom(&clipped.shape, "Android ·"));
        let detail_bottom = detail_bottom.expect("the detail line was drawn");
        let row_bottom = row_top + ROW_HEIGHT;
        assert!(
            detail_bottom <= row_bottom - 8.0,
            "the detail line ends at {detail_bottom}, within {:.1} px of the row \
             that ends at {row_bottom}: a row keeps a margin under its last line",
            row_bottom - detail_bottom,
        );
    }
}
