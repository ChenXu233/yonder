//! The Windows client's visual language, adapted for touch.
//!
//! `src/ui/theme.rs` in the desktop workspace owns the palette, the type scale
//! and the control density. The Android controller mirrors that file so both
//! clients read as one product; only the metrics that a finger needs differ:
//! taller controls, larger body text, roomier rows and larger corner radii.

use egui::{Color32, FontId, Margin, Stroke, vec2};

// -- palette (identical to the desktop theme) --------------------------------

pub const BG: Color32 = Color32::from_rgb(22, 26, 33);
pub const SIDEBAR: Color32 = Color32::from_rgb(16, 20, 26);
pub const SURFACE: Color32 = Color32::from_rgb(31, 37, 47);
pub const LINE: Color32 = Color32::from_rgb(45, 53, 66);
pub const TEXT: Color32 = Color32::from_rgb(231, 235, 242);
pub const MUTED: Color32 = Color32::from_rgb(156, 167, 184);
pub const ACCENT: Color32 = Color32::from_rgb(0, 153, 147);
pub const ACCENT_LIGHT: Color32 = Color32::from_rgb(130, 220, 213);
pub const GREEN: Color32 = Color32::from_rgb(102, 207, 156);
pub const AMBER: Color32 = Color32::from_rgb(238, 190, 111);
pub const RED: Color32 = Color32::from_rgb(241, 125, 132);
pub const HOVER: Color32 = Color32::from_rgb(44, 54, 69);
pub const BORDER_FOCUS: Color32 = Color32::from_rgb(48, 126, 123);
pub const SELECTION: Color32 = Color32::from_rgb(21, 78, 78);
pub const ACTIVE: Color32 = Color32::from_rgb(26, 64, 65);
pub const DISABLED: Color32 = Color32::from_gray(90);

// -- type scale --------------------------------------------------------------

pub const BODY: f32 = 16.0;
pub const SMALL: f32 = 13.0;
pub const TINY: f32 = 12.0;
pub const TITLE: f32 = 26.0;
pub const DIALOG_TITLE: f32 = 22.0;
pub const SECTION: f32 = 17.0;

// -- metrics -----------------------------------------------------------------

/// The desktop control is 34 px; a finger needs more.
pub const CONTROL_HEIGHT: f32 = 46.0;
pub const CONTROL_RADIUS: u8 = 8;
pub const PANEL_RADIUS: u8 = 14;
pub const ICON_STROKE: f32 = 1.6;
/// Horizontal page margin.
pub const PAGE_MARGIN: f32 = 18.0;
/// The width a page's content is laid out in. A phone held sideways gives a
/// page twice the width it was drawn for, and a row stretched across all of it
/// puts the name and the device id at opposite edges of the screen; the column
/// keeps the page the shape it was designed in, in either orientation.
pub const COLUMN_WIDTH: f32 = 640.0;
pub const LOGO_HEIGHT: f32 = 34.0;

/// The sign-in card: the desktop's 460 px column, capped by the screen.
pub const LOGIN_CARD_WIDTH: f32 = 460.0;
pub const LOGIN_CARD_MARGIN: f32 = 22.0;

/// A device row, and the picture at its start.
pub const ROW_HEIGHT: f32 = 84.0;
pub const ROW_RADIUS: f32 = 12.0;
pub const TILE_SIZE: egui::Vec2 = egui::Vec2::new(104.0, 58.0);

/// The input field's inner margin; the height comes from [`CONTROL_HEIGHT`].
pub const INPUT_MARGIN: Margin = Margin::symmetric(14, 8);

pub fn typography(style: &mut egui::Style) {
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(BODY));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(BODY));
    style
        .text_styles
        .insert(egui::TextStyle::Small, FontId::proportional(SMALL));
    style
        .text_styles
        .insert(egui::TextStyle::Heading, FontId::proportional(TITLE));
    style
        .text_styles
        .insert(egui::TextStyle::Monospace, FontId::monospace(SMALL));
}

/// The shared control appearance: every surface, button and field of the app.
pub fn configure(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = BG;
    style.visuals.window_fill = BG;
    style.visuals.extreme_bg_color = SIDEBAR;
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.weak_text_color = Some(MUTED);
    style.visuals.error_fg_color = RED;
    style.visuals.warn_fg_color = AMBER;
    style.visuals.selection.bg_fill = SELECTION;
    style.visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    style.visuals.window_corner_radius = PANEL_RADIUS.into();
    style.visuals.window_stroke = Stroke::new(1.0, LINE);
    style.visuals.striped = false;
    style.visuals.slider_trailing_fill = true;
    style.visuals.text_cursor.stroke = Stroke::new(2.0, ACCENT);

    typography(&mut style);
    style.spacing.interact_size = vec2(120.0, CONTROL_HEIGHT);
    style.spacing.button_padding = vec2(16.0, 10.0);
    style.spacing.item_spacing = vec2(10.0, 10.0);
    style.spacing.window_margin = Margin::same(18);
    style.spacing.menu_width = 240.0;
    style.interaction.selectable_labels = false;
    style.drag_value_text_style = egui::TextStyle::Body;

    for widgets in [
        &mut style.visuals.widgets.noninteractive,
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.open,
    ] {
        widgets.bg_fill = SURFACE;
        widgets.weak_bg_fill = SURFACE;
        widgets.bg_stroke = Stroke::new(1.0, LINE);
        widgets.fg_stroke = Stroke::new(1.0, TEXT);
        widgets.corner_radius = CONTROL_RADIUS.into();
    }
    let hovered = &mut style.visuals.widgets.hovered;
    hovered.bg_fill = HOVER;
    hovered.weak_bg_fill = HOVER;
    hovered.bg_stroke = Stroke::new(1.0, BORDER_FOCUS);
    hovered.fg_stroke = Stroke::new(1.0, TEXT);
    hovered.corner_radius = CONTROL_RADIUS.into();

    let active = &mut style.visuals.widgets.active;
    active.bg_fill = ACTIVE;
    active.weak_bg_fill = ACTIVE;
    active.bg_stroke = Stroke::new(1.0, ACCENT);
    active.fg_stroke = Stroke::new(1.0, TEXT);
    active.corner_radius = CONTROL_RADIUS.into();

    ctx.set_style_of(egui::Theme::Dark, style);
}
