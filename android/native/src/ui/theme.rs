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

use std::cell::Cell;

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

// Thread-local on all platforms: production egui draws on one UI thread, and
// parallel host tests must never flip `pal()` underneath another test thread.
thread_local! {
    static ACTIVE_PALETTE: Cell<usize> = const { Cell::new(0) };
}

/// Active palette on the current thread (dark by default).
pub fn pal() -> ThemePalette {
    palette_for_index(current_palette_index())
}

/// Select palette `0` = dark, `1` = light on this thread (other indices map to
/// dark). Rebuilds `Style` only via [`apply`] / [`configure`].
pub fn apply_palette_index(index: usize) {
    ACTIVE_PALETTE.with(|p| p.set(usize::from(index == 1)));
}

pub fn current_palette_index() -> usize {
    ACTIVE_PALETTE.with(Cell::get)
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

/// Base (unscaled) type scale; callers get W-14 scaling via [`apply`].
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

/// User-facing theme preference stored in `Preferences.theme` (`system`/`dark`/`light`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    #[default]
    System,
    Dark,
    #[allow(dead_code)] // Constructed by settings_extra.rs (outside ui-preview).
    Light,
}

impl ThemeChoice {
    #[allow(dead_code)] // Used by prefs.rs (outside ui-preview).
    pub const fn pref_id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    #[allow(dead_code)] // Used by prefs.rs (outside ui-preview).
    pub fn from_pref_str(s: &str) -> Self {
        match s.trim() {
            "dark" => Self::Dark,
            "light" => Self::Light,
            _ => Self::System,
        }
    }
}

/// Shared real-Bold family name (`fonts::install_fonts` binds it to `noto-sc-bold`).
pub fn bold_family() -> egui::FontFamily {
    egui::FontFamily::Name("Strong".into())
}

/// Resolve the Bold family for a widget inside the current pass.
///
/// When `fonts::install_fonts` ran (production startup and font tests),
/// `"Strong"` is bound before the pass and returned directly. On a bare
/// `Context` that never installed fonts (e.g. legacy unit tests constructing
/// `Context::default()` and calling a widget directly), queue a one-time
/// fallback binding of `"Strong"` to the default Proportional font list for the
/// NEXT pass (`set_fonts` applies at pass start) and use `Proportional` for this
/// pass only, so no pass ever panics on an unbound family name.
pub fn bold_family_for(ctx: &egui::Context) -> egui::FontFamily {
    let strong = bold_family();
    let bound = ctx.fonts(|view| view.families().contains(&strong));
    if bound {
        return strong;
    }
    let queued_id = egui::Id::new("yonder-strong-fallback-queued");
    let queued = ctx.data(|d| d.get_temp::<bool>(queued_id)).unwrap_or(false);
    if !queued {
        let mut defs = ctx.fonts(|view| view.definitions().clone());
        let fallback = defs
            .families
            .get(&egui::FontFamily::Proportional)
            .cloned()
            .unwrap_or_else(|| vec!["Ubuntu-Light".to_owned()]);
        defs.families.insert(strong, fallback);
        ctx.set_fonts(defs);
        ctx.data_mut(|d| d.insert_temp(queued_id, true));
    }
    egui::FontFamily::Proportional
}

/// Resolve whether dark mode is active for `choice` given system night mode.
pub fn resolve_dark(choice: ThemeChoice, system_night: bool) -> bool {
    match choice {
        ThemeChoice::Dark => true,
        ThemeChoice::Light => false,
        ThemeChoice::System => system_night,
    }
}

fn font_scale_id() -> egui::Id {
    egui::Id::new("yonder-theme-current-font-scale")
}

/// Current normalized `fontScale` last applied to `ctx` (1.0 before first apply).
pub fn current_font_scale(ctx: &egui::Context) -> f32 {
    ctx.data(|d| d.get_temp::<f32>(font_scale_id()))
        .unwrap_or(1.0)
        .max(crate::metrics::MIN_FONT_SCALE)
}

/// Scaled `TextStyle` point sizes for Option B (`zoom_factor` stays 1.0).
///
/// Bases are `SMALL` (13) for Small/Monospace, `BODY` (16) for Body/Button and
/// `TITLE` (26) for Heading — all >= 12 and non-decreasing. Uses
/// `metrics::scaled_font_size` (`(base.max(12) * clamp(scale, 0.5, 3.0)).round()`)
/// and additionally floors the result at `MIN_FONT_PT` (12) so `font_scale < 1`
/// never renders text smaller than 12pt. `Spinner.size` is never scaled here.
pub fn scaled_text_style_sizes(font_scale: f32) -> Vec<(egui::TextStyle, f32)> {
    [
        (egui::TextStyle::Small, SMALL),
        (egui::TextStyle::Monospace, SMALL),
        (egui::TextStyle::Body, BODY),
        (egui::TextStyle::Button, BODY),
        (egui::TextStyle::Heading, TITLE),
    ]
    .into_iter()
    .map(|(ts, base)| {
        let size =
            crate::metrics::scaled_font_size(base, font_scale).max(crate::metrics::MIN_FONT_PT);
        (ts, size)
    })
    .collect()
}

fn typography_for_scale(style: &mut egui::Style, font_scale: f32) {
    typography(style);
    for (ts, size) in scaled_text_style_sizes(font_scale) {
        if let Some(font_id) = style.text_styles.get_mut(&ts) {
            font_id.size = size;
        }
    }
}

fn style_for_palette(dark: bool, font_scale: f32) -> egui::Style {
    let p = if dark { DARK } else { LIGHT };
    let mut style = egui::Style::default();
    style.visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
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

    typography_for_scale(&mut style, font_scale);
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
    active.fg_stroke = Stroke::new(1.0, p.primary_button_text());
    active.corner_radius = CONTROL_RADIUS.into();
    style
}

/// Apply theme choice, Option B `fontScale` and dark/light palette to `ctx`.
///
/// Only touches palette index, `zoom_factor` (forced to 1.0), `ThemePreference`,
/// `Style` slots and cached `fontScale`; never touches `FontDefinitions`, layout
/// sizes in px (`Spinner.size` untouched) or any session/transport state.
pub fn apply(ctx: &egui::Context, choice: ThemeChoice, font_scale: f32, system_night: bool) {
    let dark = resolve_dark(choice, system_night);
    let fs = crate::metrics::clamp_font_scale(font_scale);
    apply_palette_index(if dark { 0 } else { 1 });
    ctx.options_mut(|o| o.zoom_factor = 1.0);
    ctx.data_mut(|d| d.insert_temp(font_scale_id(), fs));
    ctx.set_theme(if dark {
        egui::ThemePreference::Dark
    } else {
        egui::ThemePreference::Light
    });
    ctx.set_style_of(egui::Theme::Dark, style_for_palette(true, fs));
    ctx.set_style_of(egui::Theme::Light, style_for_palette(false, fs));
}

/// Deterministic default (dark palette, fontScale 1.0) used by tests/preview.
pub fn configure(ctx: &egui::Context) {
    apply(ctx, ThemeChoice::Dark, 1.0, true);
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
