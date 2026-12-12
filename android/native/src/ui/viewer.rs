//! The viewer: the remote picture on the whole panel, and the controls that
//! live in the black the picture does not use.
//!
//! The picture owns the screen and is letterboxed into it at its own aspect
//! ratio, so a phone is never the shape of the desktop being watched: there is
//! always a band of black on two opposite sides. Those bands are where the
//! controls go — in the rails beside the picture when the phone is lying down,
//! in the bars above and below it when it is standing up. Covering the picture
//! to reach a quality tier is the one thing a viewer must not do.
//!
//! The controls are a HUD: they appear on a tap, fade out on their own, and the
//! picture is the only thing left on screen.

use egui::{Color32, Rect, RichText, Stroke, StrokeKind, pos2, vec2};

use super::controls;
use super::icons::Icon;
use super::theme::{self, BODY, LINE, MUTED, PANEL_RADIUS, SMALL, TEXT, TINY};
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

/// The margin a rail keeps from the picture and from the screen edge.
const RAIL_MARGIN: f32 = 8.0;
/// The gap between the controls stacked in a rail.
const CHIP_GAP: f32 = 6.0;
/// The shortest a tier chip may be squeezed to before the rail is too crowded
/// to be worth docking into.
const MIN_CHIP: f32 = 28.0;
/// The narrowest band that can hold a control with a margin on each side of it.
const MIN_DOCK: f32 = theme::CONTROL_HEIGHT + 16.0;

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

/// Where the controls sit.
///
/// The letterboxing leaves two bands of black. Docking the controls into them
/// keeps the remote desktop uncovered; when the picture happens to be the
/// shape of the panel there is no band to dock into, and the controls go back
/// to floating over the picture's edges.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dock {
    /// No band is wide enough: the bars float over the picture.
    Overlay,
    /// A phone held upright watching a wide desktop: the bars take the bands
    /// above and below the picture.
    Bands { top: Rect, bottom: Rect },
    /// A phone held sideways: the tiers and the actions take the pillars
    /// beside the picture.
    Rails { left: Rect, right: Rect },
}

/// The height a side rail needs: five tiers at their smallest, a control above
/// and below them, and the rail's own margins.
fn rail_height_needed() -> f32 {
    let tiers = Tier::STRIP.len() as f32;
    RAIL_MARGIN * 2.0
        + tiers * MIN_CHIP
        + (tiers - 1.0) * CHIP_GAP
        + theme::CONTROL_HEIGHT * 2.0
        + CHIP_GAP * 2.0
}

/// Where this picture's leftover bands can hold the controls.
///
/// The sides win over the top and bottom: a phone held sideways has width to
/// spare and no height at all, and the tier stack reads better as a pillar
/// than as a strip that eats the desktop's top or bottom edge.
pub fn dock(area: Rect, picture: Rect) -> Dock {
    let side = (picture.left() - area.left()).min(area.right() - picture.right());
    let band = (picture.top() - area.top()).min(area.bottom() - picture.bottom());

    if side >= MIN_DOCK && side >= band && rail_height_needed() <= area.height() {
        return Dock::Rails {
            left: Rect::from_min_max(
                pos2(area.left(), area.top()),
                pos2(picture.left(), area.bottom()),
            ),
            right: Rect::from_min_max(
                pos2(picture.right(), area.top()),
                pos2(area.right(), area.bottom()),
            ),
        };
    }
    // The bottom strip is two rows tall on a narrow panel; the band has to
    // hold it whole, or it would spill back over the picture.
    if band >= MIN_DOCK.max(strip_height(area)) {
        let top_height = MIN_DOCK.min(band);
        let bottom_height = strip_height(area).min(band);
        return Dock::Bands {
            top: top_band(area, top_height),
            bottom: bottom_band(area, bottom_height),
        };
    }
    Dock::Overlay
}

/// A bar that floats over the picture: lifted off the panel's edge by a
/// margin, and inset sideways, so it reads as laid on top rather than as the
/// panel's own edge. `at_top` says which edge to lift it from.
fn floated(bar: Rect, at_top: bool) -> Rect {
    let width = bar.width() - RAIL_MARGIN * 2.0;
    if width <= 0.0 {
        return bar;
    }
    let top = if at_top {
        bar.top() + RAIL_MARGIN
    } else {
        bar.top() - RAIL_MARGIN
    };
    Rect::from_min_size(
        pos2(bar.left() + RAIL_MARGIN, top),
        vec2(width, bar.height()),
    )
}

/// The title bar's rect: the top edge of the panel.
fn top_band(area: Rect, height: f32) -> Rect {
    Rect::from_min_size(area.min, vec2(area.width(), height))
}

/// The control strip's rect: the bottom edge of the panel.
fn bottom_band(area: Rect, height: f32) -> Rect {
    Rect::from_min_size(
        pos2(area.left(), area.bottom() - height),
        vec2(area.width(), height),
    )
}

/// Draws the viewer. `tapped` says the picture itself was tapped, which is how
/// the controls come back — and how they are dismissed early.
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

    // The controls fade rather than switch: a HUD that pops in is a splash of
    // chrome over the thing being watched.
    let fade = ui
        .ctx()
        .animate_bool_with_time(ui.id().with("chrome"), view.chrome, 0.16);
    if fade <= 0.0 {
        return;
    }
    let mut chrome = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(area)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    chrome.set_opacity(fade);

    match dock(area, target) {
        Dock::Rails { left, right } => {
            left_rail(&mut chrome, left, &view, action);
            tiers_rail(&mut chrome, right, &view, action);
        }
        Dock::Bands { top, bottom } => {
            top_bar(&mut chrome, top, Seat::Band, &view, action);
            bottom_bar(&mut chrome, bottom, Seat::Band, &view, action);
        }
        Dock::Overlay => {
            // Floated over the picture's own edges, held off the panel's edge
            // by a margin so they read as laid on top of it.
            top_bar(
                &mut chrome,
                floated(top_band(area, MIN_DOCK), true),
                Seat::Floating,
                &view,
                action,
            );
            bottom_bar(
                &mut chrome,
                floated(bottom_band(area, strip_height(area)), false),
                Seat::Floating,
                &view,
                action,
            );
        }
    }
}

/// The left rail: the way out, what is being watched, what the stream is, and
/// the two actions worth a tap mid-stream — stacked in the black pillar beside
/// the picture, where a thumb reaches them without covering the desktop.
fn left_rail(ui: &mut egui::Ui, rail: Rect, view: &Picture<'_>, action: &mut ViewerAction) {
    if rail.width() < MIN_DOCK || rail.height() <= 0.0 {
        return;
    }
    band_fill(ui, rail);

    let inner = rail.shrink(RAIL_MARGIN);
    let actions = theme::CONTROL_HEIGHT * 2.0 + CHIP_GAP;

    // From the top: back, the device's name, then the readout lines that have
    // room left over.
    let mut top = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                inner.min,
                pos2(inner.right(), inner.bottom() - actions - CHIP_GAP),
            ))
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    top.spacing_mut().item_spacing.y = CHIP_GAP;
    if controls::icon_button(&mut top, Icon::ArrowLeft, "返回设备页").clicked() {
        action.close = true;
    }
    if !view.alias.is_empty() {
        rail_line(&mut top, &view.alias, TEXT);
    }
    // The readout is the first thing to go when the rail runs out of height:
    // the way out and the actions are what a thumb is looking for.
    for (text, color) in readout_lines(view) {
        if top.available_height() < TINY + 4.0 {
            break;
        }
        rail_line(&mut top, text, color);
    }

    // Pinned to the bottom, where the thumb already is.
    let mut bottom = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(
                pos2(inner.left(), inner.bottom() - actions),
                vec2(inner.width(), actions),
            ))
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    bottom.spacing_mut().item_spacing.y = CHIP_GAP;
    if controls::icon_button(&mut bottom, Icon::Refresh, "重新连接").clicked() {
        action.reconnect = true;
    }
    if controls::icon_button(&mut bottom, Icon::Sliders, "观看设置").clicked() {
        action.settings = true;
    }
}

/// The right rail: the tiers as a pillar. The stack takes the rail's height
/// and divides it, so the strip fits a phone held sideways instead of costing
/// the desktop its top edge.
fn tiers_rail(ui: &mut egui::Ui, rail: Rect, view: &Picture<'_>, action: &mut ViewerAction) {
    if rail.width() < MIN_DOCK || rail.height() <= 0.0 {
        return;
    }
    band_fill(ui, rail);

    let inner = rail.shrink(RAIL_MARGIN);
    let tiers = Tier::STRIP;
    let rows = tiers.len() as f32;
    let height =
        ((inner.height() - CHIP_GAP * (rows - 1.0)) / rows).clamp(MIN_CHIP, theme::CONTROL_HEIGHT);
    let stack = height * rows + CHIP_GAP * (rows - 1.0);
    let top = inner.center().y - stack / 2.0;

    let mut column = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(
                pos2(inner.left(), top),
                vec2(inner.width(), stack),
            ))
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    column.spacing_mut().item_spacing.y = CHIP_GAP;
    for tier in tiers {
        let picked = tier == view.held;
        if tier_chip(&mut column, vec2(inner.width(), height), tier, picked).clicked() && !picked {
            action.quality = Some(tier);
        }
    }
}

/// One line of text centred in a rail. A rail is barely wider than a word, so
/// the line is cut with an ellipsis rather than wrapped: a name broken
/// mid-word ("Workstatio / n") reads as a bug.
fn rail_line(ui: &mut egui::Ui, text: &str, color: Color32) {
    let font = egui::FontId::proportional(TINY);
    let room = ui.available_width();
    let measured = |text: &str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font.clone(), color)
            .size()
            .x
    };
    let mut shown = text.to_owned();
    if measured(text) > room {
        // Drop characters from the end until the ellipsis itself fits.
        let chars: Vec<char> = text.chars().collect();
        let mut cut = chars.len();
        while cut > 0 && measured(&format!("{}…", chars[..cut].iter().collect::<String>())) > room
        {
            cut -= 1;
        }
        shown = if cut == 0 {
            String::new()
        } else {
            format!("{}…", chars[..cut].iter().collect::<String>())
        };
    }
    if shown.is_empty() {
        return;
    }
    let galley = ui
        .painter()
        .layout_no_wrap(shown, font, Color32::PLACEHOLDER);
    let (rect, _) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
}

/// The readout, one line per fact: a rail is too narrow for the strip's single
/// line, but it has height to spare.
fn readout_lines<'a>(view: &'a Picture<'_>) -> Vec<(&'a str, Color32)> {
    let mut lines: Vec<(&str, Color32)> = view
        .summary
        .split('·')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| (part, MUTED))
        .collect();
    let limit = view.limit.trim();
    if !limit.is_empty() {
        lines.push((limit, MUTED));
    }
    let error = view.error.trim();
    if !error.is_empty() {
        lines.push((error, theme::RED));
    }
    lines
}

/// How a bar sits on the panel: in a letterbox band of its own, or floating
/// over the picture because there is no band to spare.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Seat {
    Band,
    Floating,
}

impl Seat {
    fn fill(self, ui: &mut egui::Ui, bar: Rect) {
        match self {
            Seat::Band => band_fill(ui, bar),
            Seat::Floating => card_fill(ui, bar),
        }
    }
}

/// The title bar: back, the device's name, and the settings action.
fn top_bar(
    ui: &mut egui::Ui,
    bar: Rect,
    seat: Seat,
    view: &Picture<'_>,
    action: &mut ViewerAction,
) {
    seat.fill(ui, bar);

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
fn bottom_bar(
    ui: &mut egui::Ui,
    bar: Rect,
    seat: Seat,
    view: &Picture<'_>,
    action: &mut ViewerAction,
) {
    seat.fill(ui, bar);

    let single_row = strip_is_one_row(bar);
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
    row.spacing_mut().item_spacing.x = CHIP_GAP;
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
        if tier_chip(&mut row, vec2(width, theme::CONTROL_HEIGHT), tier, picked).clicked()
            && !picked
        {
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

/// One tier of the strip or the rail: a chip that lights up when it is the
/// tier the host is actually running at.
fn tier_chip(ui: &mut egui::Ui, size: egui::Vec2, tier: Tier, picked: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, picked, tier.label())
    });
    if ui.is_rect_visible(rect) {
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
            egui::FontId::proportional(if size.y < theme::CONTROL_HEIGHT {
                TINY
            } else {
                SMALL
            }),
            color,
        );
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, color);
    }
    response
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

/// The wash behind controls that sit in the letterbox bands. The band is
/// already black, so this only has to lift the controls off it; the square
/// edge keeps the boundary between band and picture a straight line.
fn band_fill(ui: &mut egui::Ui, rect: Rect) {
    ui.painter()
        .rect_filled(rect, 0, Color32::from_black_alpha(170));
}

/// The wash behind controls that float over the picture: a card, so they read
/// as something laid on top rather than a hole in the picture.
fn card_fill(ui: &mut egui::Ui, rect: Rect) {
    ui.painter()
        .rect_filled(rect, PANEL_RADIUS, Color32::from_black_alpha(170));
    ui.painter().rect_stroke(
        rect,
        PANEL_RADIUS,
        Stroke::new(1.0, LINE),
        StrokeKind::Inside,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(width: f32, height: f32) -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(width, height))
    }

    /// The picture keeps its aspect ratio inside the panel: a phone is not
    /// always the shape of the remote desktop.
    #[test]
    fn the_picture_is_letterboxed_not_stretched() {
        let area = area(400.0, 800.0);
        // A 16:9 stream in a tall panel fits the width, and is centred.
        let drawn = picture_rect(area, vec2(1920.0, 1080.0));
        assert!((drawn.width() - 400.0).abs() < 0.01);
        assert!((drawn.height() - 225.0).abs() < 0.01);
        assert!((drawn.center().y - 400.0).abs() < 0.01);
    }

    /// A 4:3 stream in a wide panel fits the height instead.
    #[test]
    fn a_taller_picture_fits_the_height() {
        let area = area(1600.0, 600.0);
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
        let upright = area(411.0, 891.0);
        let sideways = area(891.0, 411.0);
        assert!(!strip_is_one_row(upright));
        assert!(strip_is_one_row(sideways));
        assert!(strip_height(sideways) < strip_height(upright));
        // Even one row tall, the strip is a whole control plus its margins:
        // a finger still has to hit the tiers.
        assert!(strip_height(sideways) >= theme::CONTROL_HEIGHT + 16.0);
    }

    /// A phone held sideways watching a wide desktop has pillars of black
    /// beside the picture, wide enough to hold the controls: the tiers go
    /// there, not over the desktop's top or bottom edge.
    #[test]
    fn a_landscape_phone_hangs_its_controls_in_the_side_pillars() {
        let area = area(891.0, 411.0);
        let picture = picture_rect(area, vec2(1920.0, 1080.0));
        let Dock::Rails { left, right } = dock(area, picture) else {
            panic!("a 2.17:1 panel watching 16:9 has pillars to dock into");
        };
        // The rails take exactly the black, and never a point of the picture.
        // They share an edge with it, so the overlap is a line, not an area.
        assert!(left.intersect(picture).area() == 0.0);
        assert!(right.intersect(picture).area() == 0.0);
        assert!(left.width() >= MIN_DOCK && right.width() >= MIN_DOCK);
        // They own the full height, so five tiers have room to stack.
        assert!(left.height() >= rail_height_needed());
        assert_eq!(left.left(), area.left());
        assert_eq!(right.right(), area.right());
        assert_eq!(left.right(), picture.left());
        assert_eq!(right.left(), picture.right());
    }

    /// A phone held upright watching the same desktop has bands above and
    /// below instead; the bars go there and the picture stays uncovered.
    #[test]
    fn an_upright_phone_puts_its_bars_in_the_letterbox_bands() {
        let area = area(411.0, 891.0);
        let picture = picture_rect(area, vec2(1920.0, 1080.0));
        let Dock::Bands { top, bottom } = dock(area, picture) else {
            panic!("a 0.46:1 panel watching 16:9 has bands to dock into");
        };
        assert!(top.intersect(picture).area() == 0.0);
        assert!(bottom.intersect(picture).area() == 0.0);
        assert_eq!(top.top(), area.top());
        assert_eq!(bottom.bottom(), area.bottom());
        // The whole two-row strip fits in the band, so nothing spills back
        // onto the picture.
        assert!(bottom.height() >= strip_height(area) - 0.01);
    }

    /// When the picture is already the shape of the panel there is no band to
    /// dock into, and the controls go back to floating over its edges.
    #[test]
    fn a_picture_the_shape_of_the_panel_leaves_the_bars_floating() {
        let area = area(891.0, 501.0);
        let picture = picture_rect(area, vec2(1920.0, 1080.0));
        assert_eq!(dock(area, picture), Dock::Overlay);
    }

    /// A panel that is both too short for the stack and too tight for a band
    /// keeps the floating bars: there is nowhere better to put them.
    #[test]
    fn a_panel_with_no_room_left_over_floats_the_bars() {
        let area = area(900.0, 200.0);
        let picture = picture_rect(area, vec2(1920.0, 1080.0));
        assert!(area.height() < rail_height_needed());
        assert_eq!(dock(area, picture), Dock::Overlay);
    }

    /// The readout splits into one line per fact, so a narrow rail can show it
    /// without truncating "超清 · 60 FPS" into "超清 · 6…".
    #[test]
    fn the_readout_splits_into_lines_for_a_narrow_rail() {
        let view = Picture {
            texture: None,
            size: egui::Vec2::ZERO,
            connecting: false,
            status: "",
            summary: "超清 · 60 FPS",
            limit: "上限 原画",
            held: Tier::High,
            error: "",
            chrome: true,
            alias: String::new(),
        };
        let lines: Vec<&str> = readout_lines(&view)
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        assert_eq!(lines, ["超清", "60 FPS", "上限 原画"]);
    }
}
