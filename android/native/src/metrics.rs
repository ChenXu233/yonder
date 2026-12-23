//! Pure-`std` touch target, grid and fontScale layout math (`W-13` / `W-14`).
//!
//! Option B for `fontScale`: `egui::Context` `zoom_factor` stays `1.0` (1pt = 1dp
//! physical, so touch targets stay >= 48dp and remote coordinate mapping is
//! unchanged); font sizes scale via `scaled_font_size` and container row heights
//! grow elastically via `elastic_row_height`.

#![allow(dead_code)]

pub const MIN_TOUCH: f32 = 48.0;
pub const MIN_TARGET_GAP: f32 = 8.0;
pub const POINTER_TARGET_MIN: f32 = 44.0;
pub const MIN_FONT_PT: f32 = 12.0;
pub const MAX_FONT_SCALE: f32 = 3.0;
pub const MIN_FONT_SCALE: f32 = 0.5;

/// Normalize system `Configuration.fontScale`: non-finite or `<= 0` -> `1.0`,
/// clamped to `0.5..=3.0` so layout stays reachable.
pub fn clamp_font_scale(raw: f32) -> f32 {
    if !raw.is_finite() || raw <= 0.0 {
        1.0
    } else {
        raw.clamp(MIN_FONT_SCALE, MAX_FONT_SCALE)
    }
}

/// Scale a font size by `fontScale`. Bases below 12pt are lifted to 12pt first
/// so 10/10.5/11pt micro-text is eliminated. Do **not** pass `Spinner.size`
/// (widget diameter) to this function.
pub fn scaled_font_size(base_pt: f32, font_scale: f32) -> f32 {
    let base = if base_pt.is_finite() {
        base_pt.max(MIN_FONT_PT)
    } else {
        MIN_FONT_PT
    };
    (base * clamp_font_scale(font_scale)).round()
}

/// Elastic row height: at least `max(min_h, MIN_TOUCH)`, and enough to fit
/// `content_h` plus vertical padding on both sides.
pub fn elastic_row_height(content_h: f32, min_h: f32, pad_y: f32) -> f32 {
    let content = if content_h.is_finite() {
        content_h.max(0.0)
    } else {
        0.0
    };
    let min_h = if min_h.is_finite() {
        min_h.max(MIN_TOUCH)
    } else {
        MIN_TOUCH
    };
    let pad = if pad_y.is_finite() {
        pad_y.max(0.0)
    } else {
        0.0
    };
    (content + 2.0 * pad).max(min_h)
}

/// Field box height grows with scaled body text while keeping >= 48dp floor.
pub fn field_height(font_scale: f32, base_body_pt: f32) -> f32 {
    let line_h = scaled_font_size(base_body_pt, font_scale) * 1.35;
    (line_h + 20.0).max(MIN_TOUCH)
}

/// Whether `menu_row` should stack `detail` under `label` instead of putting
/// them on one line: true when system fontScale > 1.25 or side-by-side widths
/// would not fit in `avail_w` with the given gap.
pub fn should_stack_detail(
    label_w: f32,
    detail_w: f32,
    avail_w: f32,
    font_scale: f32,
    gap: f32,
) -> bool {
    if clamp_font_scale(font_scale) > 1.25 {
        return true;
    }
    if !label_w.is_finite() || !detail_w.is_finite() || !avail_w.is_finite() {
        return true;
    }
    let g = if gap.is_finite() { gap.max(0.0) } else { 0.0 };
    label_w + g + detail_w > avail_w.max(0.0)
}

/// Number of grid columns fitting `min_target` wide cells with `gap` spacing,
/// at least 1 and at most `max_cols` (0 for `max_cols == 0`).
pub fn grid_columns(avail_w: f32, min_target: f32, gap: f32, max_cols: usize) -> usize {
    if max_cols == 0 || !avail_w.is_finite() {
        return 0;
    }
    let target = if min_target.is_finite() && min_target > 0.0 {
        min_target
    } else {
        MIN_TOUCH
    };
    let g = if gap.is_finite() { gap.max(0.0) } else { 0.0 };
    let fit = ((avail_w.max(0.0) + g) / (target + g)).floor() as usize;
    fit.clamp(1, max_cols)
}

/// Cell width for `cols` equal columns inside `avail_w` separated by `gap`.
pub fn cell_width(avail_w: f32, cols: usize, gap: f32) -> f32 {
    if cols == 0 || !avail_w.is_finite() {
        return 0.0;
    }
    let g = if gap.is_finite() { gap.max(0.0) } else { 0.0 };
    ((avail_w - (cols - 1) as f32 * g) / cols as f32).max(0.0)
}

/// Max text width inside a chip of width `chip_w` with `padding_x` on each side
/// (used by `LayoutJob` truncate-at-width so text never overflows chips).
pub fn chip_text_max_width(chip_w: f32, padding_x: f32) -> f32 {
    if !chip_w.is_finite() {
        return 0.0;
    }
    (chip_w - 2.0 * padding_x.max(0.0)).max(0.0)
}

/// WCAG guard: `SELECTION` fill on `menu_row` must only paint for enabled rows.
/// Disabled rows keep `MUTED` reason text on `SURFACE` because `MUTED` on dark
/// `SELECTION` is only ~3.87:1 (< 4.5:1).
pub fn menu_row_paints_selection(selected: Option<bool>, enabled: bool) -> bool {
    selected == Some(true) && enabled
}

/// Minimum touch target check for interactive rects (precise-pointer opt-out
/// `pointer_mode` allows `POINTER_TARGET_MIN` = 44dp instead of 48dp).
pub fn target_meets_minimum(w: f32, h: f32, pointer_mode: bool) -> bool {
    let min = if pointer_mode {
        POINTER_TARGET_MIN
    } else {
        MIN_TOUCH
    };
    w >= min - 0.01 && h >= min - 0.01
}

/// Check two adjacent rects meet `min_gap` separation (touching/overlap -> false).
pub fn rects_meet_gap(
    a_l: f32,
    a_t: f32,
    a_r: f32,
    a_b: f32,
    b_l: f32,
    b_t: f32,
    b_r: f32,
    b_b: f32,
    min_gap: f32,
) -> bool {
    // Separated horizontally with sufficient gap, or vertically with sufficient gap.
    let horiz_gap = (b_l - a_r).max(a_l - b_r);
    let vert_gap = (b_t - a_b).max(a_t - b_b);
    horiz_gap >= min_gap - 0.01 || vert_gap >= min_gap - 0.01
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_scale_clamping_and_non_finite_fallback() {
        assert_eq!(clamp_font_scale(1.0), 1.0);
        assert_eq!(clamp_font_scale(0.0), 1.0);
        assert_eq!(clamp_font_scale(-2.0), 1.0);
        assert_eq!(clamp_font_scale(f32::NAN), 1.0);
        assert_eq!(clamp_font_scale(f32::INFINITY), 1.0);
        assert_eq!(clamp_font_scale(0.2), 0.5);
        assert_eq!(clamp_font_scale(10.0), 3.0);
    }

    #[test]
    fn font_sizes_eliminate_micro_text_and_scale_rounded() {
        assert_eq!(scaled_font_size(10.0, 1.0), 12.0);
        assert_eq!(scaled_font_size(10.5, 1.0), 12.0);
        assert_eq!(scaled_font_size(11.0, 1.0), 12.0);
        assert_eq!(scaled_font_size(12.0, 1.0), 12.0);
        assert_eq!(scaled_font_size(16.0, 1.3), 21.0); // 20.8 rounds to 21
        assert_eq!(scaled_font_size(16.0, 2.0), 32.0);
        assert_eq!(scaled_font_size(16.0, 3.0), 48.0);
        assert_eq!(scaled_font_size(f32::NAN, 1.0), 12.0);
    }

    #[test]
    fn elastic_height_has_48dp_floor_and_grows_with_galley() {
        assert_eq!(elastic_row_height(18.0, 48.0, 8.0), 48.0); // 18+16=34 -> 48
        assert_eq!(elastic_row_height(40.0, 48.0, 8.0), 56.0); // 40+16=56
        assert_eq!(elastic_row_height(80.0, 32.0, 6.0), 92.0); // min_h lifted to 48, content wins
        assert_eq!(elastic_row_height(f32::NAN, f32::NAN, 6.0), 48.0);
        assert!(field_height(1.0, 16.0) >= 48.0);
        assert!(field_height(2.0, 16.0) > field_height(1.0, 16.0));
    }

    #[test]
    fn detail_stacking_triggers_on_large_scale_or_narrow_width() {
        assert!(!should_stack_detail(80.0, 80.0, 300.0, 1.0, 8.0));
        assert!(should_stack_detail(80.0, 80.0, 300.0, 1.3, 8.0));
        assert!(should_stack_detail(150.0, 150.0, 300.0, 1.0, 8.0)); // 308 > 300
        assert!(!should_stack_detail(140.0, 140.0, 300.0, 1.0, 8.0)); // 288 <= 300
        assert!(should_stack_detail(f32::NAN, 10.0, 300.0, 1.0, 8.0));
    }

    #[test]
    fn grid_columns_and_cell_width_preserve_48dp_targets() {
        // Settings rate presets: max 4 columns, narrow screen drops columns.
        assert_eq!(grid_columns(192.0, 48.0, 8.0, 4), 3);
        assert!((cell_width(192.0, 3, 8.0) - 58.6667).abs() < 0.01);
        assert_eq!(grid_columns(250.0, 48.0, 8.0, 4), 4);
        assert!((cell_width(250.0, 4, 8.0) - 56.5).abs() < 0.01);
        assert_eq!(grid_columns(1000.0, 48.0, 8.0, 4), 4);
        // Very narrow still yields 1 column (never 0 panic in division).
        assert_eq!(grid_columns(30.0, 48.0, 8.0, 4), 1);
        assert_eq!(grid_columns(300.0, 48.0, 8.0, 0), 0);
        assert_eq!(cell_width(100.0, 0, 8.0), 0.0);
        // 3-column shortcut grid: 15 keys -> 5 full rows, width >= 48 even at 192dp.
        assert_eq!(grid_columns(192.0, 48.0, 8.0, 3), 3);
        assert!(cell_width(192.0, 3, 8.0) >= 48.0);
        assert_eq!(chip_text_max_width(78.0, 4.0), 70.0);
        assert_eq!(chip_text_max_width(5.0, 4.0), 0.0);
    }

    #[test]
    fn selection_fill_guard_and_target_size_rules() {
        assert!(menu_row_paints_selection(Some(true), true));
        assert!(!menu_row_paints_selection(Some(true), false));
        assert!(!menu_row_paints_selection(Some(false), true));
        assert!(!menu_row_paints_selection(None, true));

        assert!(target_meets_minimum(48.0, 48.0, false));
        assert!(!target_meets_minimum(47.9, 48.0, false));
        assert!(target_meets_minimum(44.0, 44.0, true));
        assert!(!target_meets_minimum(43.0, 48.0, true));
    }

    #[test]
    fn rects_gap_check_handles_horizontal_vertical_and_overlap() {
        assert!(rects_meet_gap(
            0.0, 0.0, 48.0, 48.0, 56.0, 0.0, 104.0, 48.0, 8.0
        ));
        assert!(!rects_meet_gap(
            0.0, 0.0, 48.0, 48.0, 55.0, 0.0, 103.0, 48.0, 8.0
        ));
        assert!(rects_meet_gap(
            0.0, 0.0, 48.0, 48.0, 0.0, 56.0, 48.0, 104.0, 8.0
        ));
        assert!(!rects_meet_gap(
            0.0, 0.0, 48.0, 48.0, 10.0, 10.0, 58.0, 58.0, 8.0
        ));
    }
}
