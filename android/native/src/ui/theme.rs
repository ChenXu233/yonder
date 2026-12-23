//! The Windows client's visual language, adapted for touch.
//!
//! `src/ui/theme.rs` in the desktop workspace owns the palette, the type scale
//! and the control density. The Android controller mirrors that file so both
//! clients read as one product; only the metrics that a finger needs differ:
//! taller controls, larger body text, roomier rows and larger corner radii.
//!
//! W-13: semantic colors come from `contrast::{DARK, LIGHT}` (19 WCAG-checked
//! tokens). Draw with `pal().<field>` so a later theme switch only changes
//! `ACTIVE_PALETTE`; `primary_fill` + white text is for solid primary buttons,
//! `accent_text` for checks/accents on `selection`, `muted` for reason text.

use std::sync::atomic::{AtomicUsize, Ordering};

use egui::{Color32, FontId, Margin, Stroke, vec2};

/// 19 semantic `egui::Color32` tokens mirroring `contrast::ThemeColors`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemePalette {
    pub bg: Color32,
    pub sidebar: Color32,
    pub surface: Color32,
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_light: Color32,
    pub green: Color32,
    pub amber: Color32,
    pub red: Color32,
    pub hover: Color32,
    pub border_focus: Color32,
    pub selection: Color32,
    pub active: Color32,
    pub disabled: Color32,
    pub primary_fill: Color32,
    pub accent_text: Color32,
    pub wash: Color32,
}

const fn c(rgb: [u8; 3]) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

impl ThemePalette {
    pub const fn from_colors(v: &crate::contrast::ThemeColors) -> Self {
        Self {
            bg: c(v.bg),
            sidebar: c(v.sidebar),
            surface: c(v.surface),
            line: c(v.line),
            text: c(v.text),
            muted: c(v.muted),
            accent: c(v.accent),
            accent_light: c(v.accent_light),
            green: c(v.green),
            amber: c(v.amber),
            red: c(v.red),
            hover: c(v.hover),
            border_focus: c(v.border_focus),
            selection: c(v.selection),
            active: c(v.active),
            disabled: c(v.disabled),
            primary_fill: c(v.primary_fill),
            accent_text: c(v.accent_text),
            wash: c(v.wash),
        }
    }

    /// Reason/disabled explanation text color (never `disabled`).
    pub const fn reason_text(&self) -> Color32 {
        self.muted
    }

    /// Text drawn on `primary_fill` (always white).
    pub const fn primary_button_text(&self) -> Color32 {
        Color32::WHITE
    }

    /// Selection checkmark / toggle indicator color (passes AA on `selection`).
    pub const fn checkmark_color(&self) -> Color32 {
        self.accent_text
    }
}

pub const DARK: ThemePalette = ThemePalette::from_colors(&crate::contrast::DARK);
pub const LIGHT: ThemePalette = ThemePalette::from_colors(&crate::contrast::LIGHT);

const fn palette_for_index(index: usize) -> ThemePalette {
    if index == 1 { LIGHT } else { DARK }
}

static ACTIVE_PALETTE: AtomicUsize = AtomicUsize::new(0);

/// Active palette (dark by default; W-14 P2 binds `prefs.theme` to
/// [`apply_palette_index`] + [`configure`]).
pub fn pal() -> ThemePalette {
    palette_for_index(current_palette_index())
}

/// Select palette `0` = dark, `1` = light (other indices map to dark). Does not
/// rebuild egui `Style`; call [`configure`] afterwards when switching live.
#[allow(dead_code)] // W-14 P2 binds prefs.theme to this entry point.
pub fn apply_palette_index(index: usize) {
    ACTIVE_PALETTE.store(usize::from(index == 1), Ordering::Relaxed);
}

pub fn current_palette_index() -> usize {
    ACTIVE_PALETTE.load(Ordering::Relaxed)
}

// -- legacy DARK snapshot aliases (kept so existing const comparisons compile) --

#[allow(dead_code)]
pub const BG: Color32 = c(crate::contrast::DARK.bg);
#[allow(dead_code)]
pub const SIDEBAR: Color32 = c(crate::contrast::DARK.sidebar);
#[allow(dead_code)]
pub const SURFACE: Color32 = c(crate::contrast::DARK.surface);
#[allow(dead_code)]
pub const LINE: Color32 = c(crate::contrast::DARK.line);
#[allow(dead_code)]
pub const TEXT: Color32 = c(crate::contrast::DARK.text);
#[allow(dead_code)]
pub const MUTED: Color32 = c(crate::contrast::DARK.muted);
#[allow(dead_code)]
pub const ACCENT: Color32 = c(crate::contrast::DARK.accent);
#[allow(dead_code)]
pub const ACCENT_LIGHT: Color32 = c(crate::contrast::DARK.accent_light);
#[allow(dead_code)]
pub const GREEN: Color32 = c(crate::contrast::DARK.green);
#[allow(dead_code)]
pub const AMBER: Color32 = c(crate::contrast::DARK.amber);
#[allow(dead_code)]
pub const RED: Color32 = c(crate::contrast::DARK.red);
#[allow(dead_code)]
pub const HOVER: Color32 = c(crate::contrast::DARK.hover);
#[allow(dead_code)]
pub const BORDER_FOCUS: Color32 = c(crate::contrast::DARK.border_focus);
#[allow(dead_code)]
pub const SELECTION: Color32 = c(crate::contrast::DARK.selection);
#[allow(dead_code)]
pub const ACTIVE: Color32 = c(crate::contrast::DARK.active);
#[allow(dead_code)]
pub const DISABLED: Color32 = c(crate::contrast::DARK.disabled);

// -- type scale --------------------------------------------------------------

pub const BODY: f32 = 16.0;
pub const SMALL: f32 = 13.0;
pub const TINY: f32 = 12.0;
pub const TITLE: f32 = 26.0;
pub const DIALOG_TITLE: f32 = 22.0;
pub const SECTION: f32 = 17.0;

// -- metrics -----------------------------------------------------------------

/// Finger touch target floor (48 dp square).
pub const MIN_TOUCH: f32 = 48.0;
/// Minimum clear gap between independent touch targets.
#[allow(dead_code)] // Used by W-13 geometry tests and W-14 layouts.
pub const MIN_TARGET_GAP: f32 = 8.0;
/// Pointer-mode precision minimum target size.
#[allow(dead_code)] // Pointer-mode precision minimum.
pub const POINTER_TARGET_MIN: f32 = 44.0;
/// Minimum control height; every touch button is at least this tall.
pub const CONTROL_HEIGHT: f32 = MIN_TOUCH;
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
/// Uses the current [`pal()`] so re-running `configure` applies a palette switch.
pub fn configure(ctx: &egui::Context) {
    let p = pal();
    let light = current_palette_index() == 1;
    let theme = if light {
        egui::Theme::Light
    } else {
        egui::Theme::Dark
    };
    ctx.set_theme(if light {
        egui::ThemePreference::Light
    } else {
        egui::ThemePreference::Dark
    });
    let mut style = (*ctx.style_of(theme)).clone();
    style.visuals = if light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    style.visuals.panel_fill = p.bg;
    style.visuals.window_fill = p.surface;
    style.visuals.extreme_bg_color = p.sidebar;
    style.visuals.override_text_color = Some(p.text);
    style.visuals.weak_text_color = Some(p.muted);
    style.visuals.error_fg_color = p.red;
    style.visuals.warn_fg_color = p.amber;
    style.visuals.selection.bg_fill = p.selection;
    style.visuals.selection.stroke = Stroke::new(1.5, p.border_focus);
    style.visuals.window_corner_radius = PANEL_RADIUS.into();
    style.visuals.window_stroke = Stroke::new(1.0, p.line);
    style.visuals.striped = false;
    style.visuals.slider_trailing_fill = true;
    style.visuals.text_cursor.stroke = Stroke::new(2.0, p.accent_text);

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
        widgets.bg_fill = p.surface;
        widgets.weak_bg_fill = p.surface;
        widgets.bg_stroke = Stroke::new(1.0, p.line);
        widgets.fg_stroke = Stroke::new(1.0, p.text);
        widgets.corner_radius = CONTROL_RADIUS.into();
    }
    let hovered = &mut style.visuals.widgets.hovered;
    hovered.bg_fill = p.hover;
    hovered.weak_bg_fill = p.hover;
    hovered.bg_stroke = Stroke::new(1.0, p.border_focus);
    hovered.fg_stroke = Stroke::new(1.0, p.text);
    hovered.corner_radius = CONTROL_RADIUS.into();

    let active = &mut style.visuals.widgets.active;
    active.bg_fill = p.primary_fill;
    active.weak_bg_fill = p.primary_fill;
    active.bg_stroke = Stroke::new(1.0, p.border_focus);
    active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    active.corner_radius = CONTROL_RADIUS.into();

    ctx.set_style_of(theme, style);
}

#[cfg(test)]
mod palette_tests {
    use super::*;
    use crate::contrast::{contrast_ratio, meets_text_aa, meets_ui_component, relative_luminance};

    fn rgb(c: Color32) -> [u8; 3] {
        [c.r(), c.g(), c.b()]
    }

    #[test]
    fn brand_accent_pinned_and_luminance() {
        assert_eq!(DARK.accent, Color32::from_rgb(0, 153, 147));
        assert_eq!(crate::contrast::DARK.accent, [0, 153, 147]);
        assert_eq!(rgb(DARK.accent), crate::contrast::DARK.accent);
        assert_eq!(rgb(LIGHT.bg), crate::contrast::LIGHT.bg);
        assert_eq!(rgb(LIGHT.primary_fill), crate::contrast::LIGHT.primary_fill);
        let ld = relative_luminance(rgb(DARK.accent));
        let ll = relative_luminance(rgb(LIGHT.accent));
        assert!((0.0..1.0).contains(&ld) && (0.0..1.0).contains(&ll));
        assert!(ld > ll, "light-theme accent darkens for AA text contrast");
        assert!((relative_luminance([0, 0, 0])).abs() < 1e-12);
        assert!((relative_luminance([255, 255, 255]) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn primary_button_text_contrast_passes() {
        for p in [DARK, LIGHT] {
            assert_eq!(p.primary_button_text(), Color32::WHITE);
            assert!(
                meets_text_aa(rgb(p.primary_button_text()), rgb(p.primary_fill)),
                "primary button ratio {:.2}",
                contrast_ratio(rgb(p.primary_button_text()), rgb(p.primary_fill))
            );
        }
    }

    #[test]
    fn reason_text_on_surfaces_passes() {
        for p in [DARK, LIGHT] {
            assert_eq!(p.reason_text(), p.muted);
            assert_ne!(p.reason_text(), p.disabled);
            for bg in [p.bg, p.surface, p.sidebar, p.hover, p.wash] {
                assert!(
                    meets_text_aa(rgb(p.reason_text()), rgb(bg)),
                    "reason text ratio {:.2}",
                    contrast_ratio(rgb(p.reason_text()), rgb(bg))
                );
                assert!(meets_text_aa(rgb(p.text), rgb(bg)));
            }
        }
    }

    #[test]
    fn selection_text_check_and_border_pass() {
        for p in [DARK, LIGHT] {
            assert!(meets_text_aa(rgb(p.text), rgb(p.selection)));
            assert!(meets_text_aa(rgb(p.checkmark_color()), rgb(p.selection)));
            assert!(meets_text_aa(rgb(p.accent_text), rgb(p.selection)));
            assert!(meets_text_aa(rgb(p.accent_light), rgb(p.selection)));
            assert!(meets_ui_component(rgb(p.border_focus), rgb(p.surface)));
            assert!(meets_ui_component(rgb(p.border_focus), rgb(p.selection)));
        }
        // Disabled reason text on `selection` is below 4.5, so callers gate
        // selection fill with `metrics::menu_row_paints_selection`.
        assert!(contrast_ratio(rgb(DARK.muted), rgb(DARK.selection)) < 4.5);
    }

    #[test]
    fn icon_indicator_contrast_passes() {
        for p in [DARK, LIGHT] {
            for fg in [p.text, p.accent_text, p.green, p.amber, p.red] {
                assert!(
                    meets_ui_component(rgb(fg), rgb(p.surface)),
                    "icon/indicator on surface {:.2}",
                    contrast_ratio(rgb(fg), rgb(p.surface))
                );
            }
            assert!(meets_ui_component(rgb(p.border_focus), rgb(p.hover)));
            assert!(meets_ui_component(rgb(p.accent_text), rgb(p.wash)));
        }
    }

    #[test]
    fn annotation_swatches_checkmark_contrast_and_palette_lookup() {
        for swatch in crate::contrast::ANNOTATION_SWATCHES {
            let mark = crate::contrast::annotation_check_mark(swatch);
            assert!(meets_text_aa(mark, swatch));
        }
        assert_eq!(palette_for_index(0), DARK);
        assert_eq!(palette_for_index(1), LIGHT);
        assert_eq!(palette_for_index(99), DARK);
    }
}
