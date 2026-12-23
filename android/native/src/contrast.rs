//! Pure-`std` WCAG contrast helpers and dark/light palettes (`W-13` / `W-14`).
//!
//! Pure RGB (`[u8; 3]`) so host tests and standalone `rustc --test -D warnings`
//! verify every ratio without `egui`. `ui/theme.rs` converts these into
//! `egui::Color32` values (`Color32::from_rgb(p.0, p.1, p.2)`), and never touches
//! desktop `crates/ui/src/theme.rs` (brand accent `ACCENT #009993` stays pinned).
//!
//! Rules enforced here:
//! - Disabled/secondary *reason text* always uses `muted` (>= 4.5:1 on surfaces),
//!   never `disabled` (`disabled` is only for titles/icons of non-essential text).
//! - Solid primary buttons fill with `primary_fill` and use white text
//!   (never `muted` or `accent_light` text on `primary_fill`).
//! - Selection checks / checkmarks use `accent_text` (>= 4.5:1 on `selection`),
//!   borders use `border_focus` (>= 3:1 on `surface`/`selection`).
//! - Floating readouts / zoom pill / sheets draw text on opaque `wash`, never on
//!   semi-transparent veil where background video would destroy contrast.

#![allow(dead_code)]

pub type Rgb = [u8; 3];

pub const WHITE: Rgb = [255, 255, 255];
pub const ANNOTATION_INK: Rgb = [22, 26, 33];

/// Six annotation swatches from `annotation_ui.rs` `COLOR_CHOICES` order:
/// red, blue, green, yellow, white, black.
pub const ANNOTATION_SWATCHES: [Rgb; 6] = [
    [255, 68, 68],
    [68, 136, 255],
    [68, 221, 119],
    [255, 216, 77],
    [255, 255, 255],
    [34, 34, 34],
];

fn channel_linear(v: u8) -> f64 {
    let c = f64::from(v) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG 2.x relative luminance in `0.0..=1.0`.
pub fn relative_luminance(c: Rgb) -> f64 {
    let r = channel_linear(c[0]);
    let g = channel_linear(c[1]);
    let b = channel_linear(c[2]);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// WCAG contrast ratio `(L_lighter + 0.05) / (L_darker + 0.05)` in `1.0..=21.0`.
pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let hi = la.max(lb);
    let lo = la.min(lb);
    (hi + 0.05) / (lo + 0.05)
}

pub fn meets_text_aa(fg: Rgb, bg: Rgb) -> bool {
    contrast_ratio(fg, bg) >= 4.5
}

pub fn meets_ui_component(fg: Rgb, bg: Rgb) -> bool {
    contrast_ratio(fg, bg) >= 3.0
}

/// Alpha composite `fg` over `bg` with opacity `alpha` in `0.0..=1.0` (clamped).
pub fn blend_over(fg: Rgb, alpha: f32, bg: Rgb) -> Rgb {
    let a = alpha.clamp(0.0, 1.0) as f64;
    let mut out = [0u8; 3];
    for i in 0..3 {
        let v = f64::from(fg[i]) * a + f64::from(bg[i]) * (1.0 - a);
        out[i] = v.round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// Pick the higher-contrast ink for an annotation check mark drawn on a color
/// swatch (dark ink on light/saturated swatches, white on black swatch).
pub fn annotation_check_mark(swatch: Rgb) -> Rgb {
    let dark = contrast_ratio(ANNOTATION_INK, swatch);
    let light = contrast_ratio(WHITE, swatch);
    if dark >= light { ANNOTATION_INK } else { WHITE }
}

/// Border color for a swatch chip so dark swatches remain distinguishable from
/// dark backgrounds even when their fill is near-black.
pub fn swatch_border_color(swatch: Rgb, bg: Rgb, muted: Rgb) -> Rgb {
    if meets_ui_component(swatch, bg) {
        swatch
    } else {
        muted
    }
}

/// 19 semantic UI colors for one theme. The first 16 names match `ThemePalette`
/// in `ui/theme.rs`; `primary_fill`, `accent_text`, `wash` are W-13 contrast tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeColors {
    pub bg: Rgb,
    pub sidebar: Rgb,
    pub surface: Rgb,
    pub line: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    pub accent: Rgb,
    pub accent_light: Rgb,
    pub green: Rgb,
    pub amber: Rgb,
    pub red: Rgb,
    pub hover: Rgb,
    pub border_focus: Rgb,
    pub selection: Rgb,
    pub active: Rgb,
    pub disabled: Rgb,
    pub primary_fill: Rgb,
    pub accent_text: Rgb,
    pub wash: Rgb,
}

impl ThemeColors {
    /// Reason/disabled explanation text color (never `disabled`).
    pub const fn reason_text(&self) -> Rgb {
        self.muted
    }

    pub const fn primary_button_text(&self) -> Rgb {
        WHITE
    }

    pub const fn checkmark_color(&self) -> Rgb {
        self.accent_text
    }
}

pub const DARK: ThemeColors = ThemeColors {
    bg: [22, 26, 33],
    sidebar: [16, 20, 26],
    surface: [31, 37, 47],
    line: [45, 53, 66],
    text: [231, 235, 242],
    muted: [156, 167, 184],
    accent: [0, 153, 147],
    accent_light: [130, 220, 213],
    green: [102, 207, 156],
    amber: [238, 190, 111],
    red: [241, 125, 132],
    hover: [44, 54, 69],
    border_focus: [64, 182, 174],
    selection: [21, 78, 78],
    active: [26, 64, 65],
    disabled: [90, 90, 90],
    primary_fill: [0, 119, 114],
    accent_text: [84, 216, 206],
    wash: [19, 25, 35],
};

pub const LIGHT: ThemeColors = ThemeColors {
    bg: [246, 248, 250],
    sidebar: [236, 239, 244],
    surface: [255, 255, 255],
    line: [138, 148, 166],
    text: [27, 31, 39],
    muted: [74, 85, 104],
    accent: [0, 107, 102],
    accent_light: [0, 105, 100],
    green: [24, 107, 58],
    amber: [122, 75, 0],
    red: [180, 35, 42],
    hover: [232, 237, 242],
    border_focus: [0, 107, 102],
    selection: [213, 239, 236],
    active: [194, 231, 227],
    disabled: [124, 133, 148],
    primary_fill: [0, 107, 102],
    accent_text: [0, 105, 100],
    wash: [255, 255, 255],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luminance_endpoints_and_symmetric_contrast() {
        assert!((relative_luminance([0, 0, 0])).abs() < 1e-12);
        assert!((relative_luminance([255, 255, 255]) - 1.0).abs() < 1e-12);
        assert!((contrast_ratio([0, 0, 0], WHITE) - 21.0).abs() < 1e-9);
        assert!(
            (contrast_ratio(WHITE, [0, 0, 0]) - contrast_ratio([0, 0, 0], WHITE)).abs() < 1e-12
        );
        assert_eq!(contrast_ratio([31, 37, 47], [31, 37, 47]), 1.0);
        // Linear segment vs gamma segment boundary behavior monotonic.
        assert!(channel_linear(12) > channel_linear(11));
        assert!(channel_linear(255) > channel_linear(254));
    }

    #[test]
    fn dark_brand_accent_is_pinned_and_corrected_tokens_exist() {
        assert_eq!(DARK.accent, [0, 153, 147]);
        assert_eq!(DARK.primary_fill, [0, 119, 114]);
        assert_eq!(DARK.accent_text, [84, 216, 206]);
        assert_eq!(DARK.border_focus, [64, 182, 174]);
        assert_eq!(DARK.wash, [19, 25, 35]);
    }

    #[test]
    fn both_palettes_pass_primary_button_and_reason_text_aa() {
        for (name, p) in [("dark", DARK), ("light", LIGHT)] {
            assert!(
                meets_text_aa(p.primary_button_text(), p.primary_fill),
                "{name} primary button text contrast {:.2} < 4.5",
                contrast_ratio(p.primary_button_text(), p.primary_fill)
            );
            for (sname, bg) in [
                ("bg", p.bg),
                ("surface", p.surface),
                ("sidebar", p.sidebar),
                ("hover", p.hover),
                ("wash", p.wash),
            ] {
                assert!(
                    meets_text_aa(p.reason_text(), bg),
                    "{name} reason text on {sname} contrast {:.2} < 4.5",
                    contrast_ratio(p.reason_text(), bg)
                );
                assert_ne!(p.reason_text(), p.disabled);
                assert!(meets_text_aa(p.text, bg), "{name} body text on {sname}");
            }
        }
    }

    #[test]
    fn both_palettes_pass_selection_text_checkmark_and_border() {
        for (name, p) in [("dark", DARK), ("light", LIGHT)] {
            assert!(
                meets_text_aa(p.text, p.selection),
                "{name} selection text {:.2}",
                contrast_ratio(p.text, p.selection)
            );
            assert!(
                meets_text_aa(p.checkmark_color(), p.selection),
                "{name} checkmark on selection {:.2}",
                contrast_ratio(p.checkmark_color(), p.selection)
            );
            assert!(
                meets_ui_component(p.border_focus, p.surface),
                "{name} border on surface {:.2}",
                contrast_ratio(p.border_focus, p.surface)
            );
            assert!(
                meets_ui_component(p.border_focus, p.selection),
                "{name} border on selection {:.2}",
                contrast_ratio(p.border_focus, p.selection)
            );
            assert!(
                meets_text_aa(p.accent_light, p.selection),
                "{name} accent_light on selection"
            );
        }
    }

    #[test]
    fn status_and_light_border_colors_meet_component_thresholds() {
        for (name, p) in [("dark", DARK), ("light", LIGHT)] {
            for (token, c) in [("green", p.green), ("amber", p.amber), ("red", p.red)] {
                assert!(
                    meets_text_aa(c, p.surface),
                    "{name} {token} on surface {:.2}",
                    contrast_ratio(c, p.surface)
                );
            }
        }
        assert!(meets_ui_component(LIGHT.line, LIGHT.surface));
        assert!(meets_ui_component(LIGHT.accent, LIGHT.surface));
    }

    #[test]
    fn disabled_reason_on_selection_fails_so_selection_fill_requires_enabled() {
        // Guard rationale test: disabled rows keep MUTED reason text, and MUTED on
        // SELECTION is only ~3.87:1 (<4.5). Therefore menu_row must paint SELECTION
        // fill only when `selected == Some(true) && enabled`; disabled rows stay
        // on SURFACE where MUTED passes AA.
        assert!(contrast_ratio(DARK.muted, DARK.selection) < 4.5);
        assert!(contrast_ratio(DARK.muted, DARK.surface) >= 4.5);
        assert!(contrast_ratio(DARK.text, DARK.selection) >= 4.5);
        assert!(contrast_ratio(DARK.accent_light, DARK.selection) >= 4.5);
    }

    #[test]
    fn all_six_annotation_swatches_have_mark_contrast_above_4_5() {
        for swatch in ANNOTATION_SWATCHES {
            let mark = annotation_check_mark(swatch);
            let ratio = contrast_ratio(mark, swatch);
            assert!(ratio >= 4.5, "swatch {swatch:?} check contrast {ratio:.2}");
        }
        assert_eq!(annotation_check_mark(ANNOTATION_SWATCHES[5]), WHITE);
        assert_eq!(
            annotation_check_mark(ANNOTATION_SWATCHES[0]),
            ANNOTATION_INK
        );
        // Dark swatch gets a visible border against dark SURFACE.
        assert!(meets_ui_component(
            swatch_border_color(ANNOTATION_SWATCHES[5], DARK.surface, DARK.muted),
            DARK.surface
        ));
    }

    #[test]
    fn blend_over_handles_alpha_clamping_and_opaque_veils() {
        assert_eq!(blend_over([10, 20, 30], 1.5, [200, 200, 200]), [10, 20, 30]);
        assert_eq!(
            blend_over([10, 20, 30], -1.0, [200, 200, 200]),
            [200, 200, 200]
        );
        assert_eq!(blend_over(WHITE, 0.5, [0, 0, 0]), [128, 128, 128]);
        // Unblended text over pure mid-gray video would drop below AA, proving why
        // HUD text must draw on opaque wash instead of bare translucent pixels.
        let washed = blend_over(DARK.text, 1.0, DARK.wash);
        assert!(meets_text_aa(washed, DARK.wash));
    }
}
