#![allow(dead_code)]
//! Pure-`std` window insets snapshot math shared by Android host logic and unit tests.
//! Snapshot slots carry four-edge *inset thicknesses* in physical px (never screen-coordinate rects).

pub const SNAPSHOT_LEN: usize = 24;

/// Four-edge occupied thickness (inset amount), NOT a screen-coordinate rectangle.
/// For example a bottom keyboard has `bottom = keyboard_height_px` and `top = 0`.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
pub struct EdgeInsets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl EdgeInsets {
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn max_edge(&self, other: &Self) -> EdgeInsets {
        EdgeInsets {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    pub fn scaled(&self, factor: f32) -> EdgeInsets {
        EdgeInsets {
            left: self.left * factor,
            top: self.top * factor,
            right: self.right * factor,
            bottom: self.bottom * factor,
        }
    }

    pub fn is_zero(&self) -> bool {
        self.left <= 0.0 && self.top <= 0.0 && self.right <= 0.0 && self.bottom <= 0.0
    }
}

/// Screen-coordinate rectangle (`right`/`bottom` are edges, not thicknesses); `points` or `px`.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    pub fn width(&self) -> f32 {
        (self.right - self.left).max(0.0)
    }

    pub fn height(&self) -> f32 {
        (self.bottom - self.top).max(0.0)
    }

    pub fn is_empty(&self) -> bool {
        self.width() <= 0.0 || self.height() <= 0.0
    }

    pub fn inset(&self, e: &EdgeInsets) -> Rect {
        let l = self.left + e.left;
        let t = self.top + e.top;
        let r = self.right - e.right;
        let b = self.bottom - e.bottom;
        normalize(l, t, r, b)
    }

    pub fn intersect(&self, o: &Self) -> Rect {
        let l = self.left.max(o.left);
        let t = self.top.max(o.top);
        let r = self.right.min(o.right);
        let b = self.bottom.min(o.bottom);
        normalize(l, t, r, b)
    }
}

fn normalize(l: f32, t: f32, mut r: f32, mut b: f32) -> Rect {
    let mut left = l;
    let mut top = t;
    if r < left {
        let m = (left + r) * 0.5;
        left = m;
        r = m;
    }
    if b < top {
        let m = (top + b) * 0.5;
        top = m;
        b = m;
    }
    Rect {
        left,
        top,
        right: r,
        bottom: b,
    }
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct InsetsSnapshot {
    pub ime: EdgeInsets,
    pub system_bars: EdgeInsets,
    pub cutout: EdgeInsets,
    pub system_gestures: EdgeInsets,
    pub mandatory_system_gestures: EdgeInsets,
    pub density: f32,
    pub font_scale: f32,
    pub ime_visible: bool,
    pub ime_animating: bool,
}

impl InsetsSnapshot {
    /// Reads 24 physical-px slots: 0..4 ime, 4..8 systemBars, 8..12 cutout, 12..16 systemGestures,
    /// 16..20 mandatorySystemGestures, 20 density, 21 fontScale, 22 imeVisible, 23 imeAnimating.
    pub fn from_slice(v: &[f32]) -> Option<Self> {
        if v.len() < SNAPSHOT_LEN {
            return None;
        }
        for value in &v[..20] {
            if !value.is_finite() {
                return None;
            }
        }
        let edge = |base: usize| EdgeInsets {
            left: v[base].max(0.0),
            top: v[base + 1].max(0.0),
            right: v[base + 2].max(0.0),
            bottom: v[base + 3].max(0.0),
        };
        let positive_scale = |raw: f32| {
            if raw.is_finite() && raw > 0.0 {
                raw
            } else {
                1.0
            }
        };
        Some(Self {
            ime: edge(0),
            system_bars: edge(4),
            cutout: edge(8),
            system_gestures: edge(12),
            mandatory_system_gestures: edge(16),
            density: positive_scale(v[20]),
            font_scale: positive_scale(v[21]),
            ime_visible: v[22] >= 0.5,
            ime_animating: v[23] >= 0.5,
        })
    }

    /// Converts physical-px thicknesses to egui/logical points; `density`, `font_scale` and flags stay.
    pub fn scaled_to_points(&self, ppp: f32) -> Self {
        let factor = 1.0 / ppp.max(0.01);
        Self {
            ime: self.ime.scaled(factor),
            system_bars: self.system_bars.scaled(factor),
            cutout: self.cutout.scaled(factor),
            system_gestures: self.system_gestures.scaled(factor),
            mandatory_system_gestures: self.mandatory_system_gestures.scaled(factor),
            ..*self
        }
    }

    /// Safe content rectangle in the same unit as `screen_w`/`screen_h` (convert via `scaled_to_points` first).
    /// When avoiding IME, `bottom` takes `max(ime.bottom, system_bars.bottom, cutout.bottom)` — never sums them.
    pub fn content_safe_rect(&self, screen_w: f32, screen_h: f32, avoid_ime: bool) -> Rect {
        let ime_active = avoid_ime && (self.ime_visible || self.ime_animating);
        let left = if ime_active {
            self.ime
                .left
                .max(self.system_bars.left)
                .max(self.cutout.left)
        } else {
            self.system_bars.left.max(self.cutout.left)
        };
        let right = if ime_active {
            self.ime
                .right
                .max(self.system_bars.right)
                .max(self.cutout.right)
        } else {
            self.system_bars.right.max(self.cutout.right)
        };
        let top = self.system_bars.top.max(self.cutout.top);
        let bottom = if ime_active {
            self.ime
                .bottom
                .max(self.system_bars.bottom)
                .max(self.cutout.bottom)
        } else {
            self.system_bars.bottom.max(self.cutout.bottom)
        };
        Rect {
            left: 0.0,
            top: 0.0,
            right: screen_w,
            bottom: screen_h,
        }
        .inset(&EdgeInsets {
            left,
            top,
            right,
            bottom,
        })
    }

    pub fn back_gesture_margins(&self) -> (f32, f32) {
        (
            self.system_gestures
                .left
                .max(self.mandatory_system_gestures.left),
            self.system_gestures
                .right
                .max(self.mandatory_system_gestures.right),
        )
    }

    pub fn bottom_chrome_margin(&self, avoid_ime: bool) -> f32 {
        if avoid_ime && self.ime_visible {
            self.ime.bottom
        } else {
            self.system_bars
                .bottom
                .max(self.mandatory_system_gestures.bottom)
        }
    }

    /// Returns how much the visible window / ScrollArea offset must move so `[field_top, field_bottom]`
    /// is fully visible inside `[visible_top, visible_bottom]`:
    /// positive = field overflows bottom (scroll offset increases by delta); negative = field overflows
    /// top (scroll offset decreases by |delta|); 0.0 = already fully visible.
    pub fn scroll_delta_to_reveal(
        field_top: f32,
        field_bottom: f32,
        visible_top: f32,
        visible_bottom: f32,
    ) -> f32 {
        scroll_delta_to_reveal(field_top, field_bottom, visible_top, visible_bottom)
    }
}

pub fn scroll_delta_to_reveal(
    field_top: f32,
    field_bottom: f32,
    visible_top: f32,
    visible_bottom: f32,
) -> f32 {
    if field_bottom > visible_bottom {
        field_bottom - visible_bottom
    } else if field_top < visible_top {
        -(visible_top - field_top)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_vec() -> Vec<f32> {
        let mut v = vec![0.0; SNAPSHOT_LEN];
        v[20] = 2.75;
        v[21] = 1.15;
        v
    }

    fn snap_with_ime(ime_bottom: f32, nav_bottom: f32, visible: bool) -> InsetsSnapshot {
        let mut v = base_vec();
        v[3] = ime_bottom;
        v[7] = nav_bottom;
        v[22] = if visible { 1.0 } else { 0.0 };
        InsetsSnapshot::from_slice(&v).unwrap()
    }

    #[test]
    fn snapshot_len_constant() {
        assert_eq!(SNAPSHOT_LEN, 24);
    }

    #[test]
    fn from_slice_short_array_none() {
        assert!(InsetsSnapshot::from_slice(&[]).is_none());
        assert!(InsetsSnapshot::from_slice(&base_vec()[..23]).is_none());
        assert!(InsetsSnapshot::from_slice(&base_vec()).is_some());
    }

    #[test]
    fn from_slice_non_finite_inset_slot_none() {
        let mut v = base_vec();
        v[0] = f32::NAN;
        assert!(InsetsSnapshot::from_slice(&v).is_none());
        v = base_vec();
        v[19] = f32::INFINITY;
        assert!(InsetsSnapshot::from_slice(&v).is_none());
    }

    #[test]
    fn from_slice_density_fontscale_fallback_one() {
        for bad in [f32::NAN, f32::INFINITY, 0.0, -2.0] {
            let mut v = base_vec();
            v[20] = bad;
            v[21] = bad;
            let s = InsetsSnapshot::from_slice(&v).unwrap();
            assert_eq!(s.density, 1.0);
            assert_eq!(s.font_scale, 1.0);
        }
        let s = InsetsSnapshot::from_slice(&base_vec()).unwrap();
        assert_eq!(s.density, 2.75);
        assert_eq!(s.font_scale, 1.15);
    }

    #[test]
    fn from_slice_negative_insets_clamped_to_zero() {
        let mut v = base_vec();
        v[0] = -5.0;
        v[7] = -10.0;
        v[13] = -1.0;
        let s = InsetsSnapshot::from_slice(&v).unwrap();
        assert_eq!(s.ime.top, 0.0);
        assert_eq!(s.system_bars.bottom, 0.0);
        assert_eq!(s.system_gestures.top, 0.0);
    }

    #[test]
    fn from_slice_flags_and_edge_mapping() {
        let mut v = base_vec();
        v[0] = 1.0;
        v[1] = 2.0;
        v[2] = 3.0;
        v[3] = 4.0;
        v[4] = 5.0;
        v[8] = 9.0;
        v[12] = 13.0;
        v[16] = 17.0;
        v[22] = 0.6;
        v[23] = 0.4;
        let s = InsetsSnapshot::from_slice(&v).unwrap();
        assert_eq!(s.ime, EdgeInsets::new(1.0, 2.0, 3.0, 4.0));
        assert_eq!(s.system_bars.left, 5.0);
        assert_eq!(s.cutout.left, 9.0);
        assert_eq!(s.system_gestures.left, 13.0);
        assert_eq!(s.mandatory_system_gestures.left, 17.0);
        assert!(s.ime_visible);
        assert!(!s.ime_animating);
    }

    #[test]
    fn edge_insets_helpers() {
        let a = EdgeInsets::new(1.0, 9.0, 3.0, 2.0);
        let b = EdgeInsets::new(4.0, 2.0, 1.0, 8.0);
        assert_eq!(a.max_edge(&b), EdgeInsets::new(4.0, 9.0, 3.0, 8.0));
        assert_eq!(a.scaled(0.5), EdgeInsets::new(0.5, 4.5, 1.5, 1.0));
        assert!(EdgeInsets::default().is_zero());
        assert!(!a.is_zero());
    }

    #[test]
    fn rect_dimensions_and_inset() {
        let r = Rect {
            left: 0.0,
            top: 0.0,
            right: 100.0,
            bottom: 200.0,
        };
        let i = r.inset(&EdgeInsets::new(10.0, 20.0, 30.0, 40.0));
        assert_eq!(
            i,
            Rect {
                left: 10.0,
                top: 20.0,
                right: 70.0,
                bottom: 160.0
            }
        );
        assert_eq!(i.width(), 60.0);
        assert_eq!(i.height(), 140.0);
        assert!(!i.is_empty());
    }

    #[test]
    fn rect_inset_extreme_normalizes_non_negative() {
        let r = Rect {
            left: 0.0,
            top: 0.0,
            right: 100.0,
            bottom: 50.0,
        };
        let i = r.inset(&EdgeInsets::new(80.0, 40.0, 80.0, 40.0));
        assert_eq!(i.width(), 0.0);
        assert_eq!(i.height(), 0.0);
        assert!(i.is_empty());
        assert_eq!(i.left, i.right);
        assert_eq!(i.top, i.bottom);
    }

    #[test]
    fn rect_intersect_disjoint_normalizes() {
        let a = Rect {
            left: 0.0,
            top: 0.0,
            right: 10.0,
            bottom: 10.0,
        };
        let b = Rect {
            left: 20.0,
            top: 30.0,
            right: 40.0,
            bottom: 50.0,
        };
        let c = a.intersect(&b);
        assert_eq!(c.width(), 0.0);
        assert_eq!(c.height(), 0.0);
        let d = a.intersect(&Rect {
            left: 5.0,
            top: 5.0,
            right: 15.0,
            bottom: 15.0,
        });
        assert_eq!(
            d,
            Rect {
                left: 5.0,
                top: 5.0,
                right: 10.0,
                bottom: 10.0
            }
        );
    }

    #[test]
    fn scaled_to_points_divides_by_ppp() {
        let s = snap_with_ime(900.0, 80.0, true);
        let p = s.scaled_to_points(2.5);
        assert!((p.ime.bottom - 360.0).abs() < 1e-4);
        assert!((p.system_bars.bottom - 32.0).abs() < 1e-4);
        assert_eq!(p.density, s.density);
        assert_eq!(p.font_scale, s.font_scale);
        assert!(p.ime_visible);
        // Non-positive ppp clamped safely.
        let p0 = s.scaled_to_points(0.0);
        assert!(p0.ime.bottom.is_finite() && p0.ime.bottom > 0.0);
    }

    #[test]
    fn content_safe_rect_ime_and_nav_take_max_not_sum() {
        let s = snap_with_ime(900.0, 80.0, true);
        let r = s.content_safe_rect(411.0, 2000.0, true);
        assert!((r.bottom - (2000.0 - 900.0)).abs() < 1e-4);
        assert!((r.height() - 1100.0).abs() < 1e-4);
        // Avoid_ime = false keeps nav bar only.
        let r2 = s.content_safe_rect(411.0, 2000.0, false);
        assert!((r2.bottom - (2000.0 - 80.0)).abs() < 1e-4);
    }

    #[test]
    fn content_safe_rect_non_ime_bottom_uses_bars() {
        let s = snap_with_ime(900.0, 80.0, false);
        let r = s.content_safe_rect(411.0, 2000.0, true);
        assert!((r.bottom - 1920.0).abs() < 1e-4);
    }

    #[test]
    fn content_safe_rect_cutout_vs_status_bar_max() {
        let mut v = base_vec();
        v[5] = 40.0; // systemBars top
        v[9] = 100.0; // cutout top
        v[4] = 30.0;
        v[8] = 50.0;
        let s = InsetsSnapshot::from_slice(&v).unwrap();
        let r = s.content_safe_rect(411.0, 891.0, true);
        assert_eq!(r.top, 100.0);
        assert_eq!(r.left, 50.0);
    }

    #[test]
    fn content_safe_rect_ime_animating_counts_as_avoid_ime() {
        let mut v = base_vec();
        v[3] = 500.0;
        v[7] = 80.0;
        v[22] = 0.0;
        v[23] = 1.0;
        let s = InsetsSnapshot::from_slice(&v).unwrap();
        assert!(!s.ime_visible && s.ime_animating);
        assert_eq!(s.content_safe_rect(400.0, 1000.0, true).bottom, 500.0);
        assert_eq!(s.content_safe_rect(400.0, 1000.0, false).bottom, 920.0);
    }

    #[test]
    fn content_safe_rect_tiny_screen_never_negative_size() {
        let s = snap_with_ime(900.0, 80.0, true);
        let r = s.content_safe_rect(50.0, 120.0, true);
        assert!(r.width() >= 0.0);
        assert!(r.height() >= 0.0);
        assert!(r.left <= r.right && r.top <= r.bottom);
    }

    #[test]
    fn back_gesture_margins_and_chrome_margin() {
        let mut v = base_vec();
        v[12] = 44.0;
        v[15] = 40.0;
        v[16] = 30.0;
        v[18] = 60.0;
        v[7] = 80.0;
        v[3] = 900.0;
        v[22] = 1.0;
        let s = InsetsSnapshot::from_slice(&v).unwrap();
        assert_eq!(s.back_gesture_margins(), (44.0, 60.0));
        assert_eq!(s.bottom_chrome_margin(true), 900.0);
        assert_eq!(s.bottom_chrome_margin(false), 80.0);
        assert_eq!(
            s.bottom_chrome_margin(true).max(0.0),
            s.bottom_chrome_margin(true)
        );
    }

    #[test]
    fn bottom_chrome_margin_falls_back_when_ime_hidden() {
        let s = snap_with_ime(900.0, 80.0, false);
        assert_eq!(s.bottom_chrome_margin(true), 80.0);
    }

    #[test]
    fn scroll_delta_to_reveal_bottom_overflow_positive() {
        assert_eq!(
            InsetsSnapshot::scroll_delta_to_reveal(700.0, 820.0, 0.0, 800.0),
            20.0
        );
        assert_eq!(scroll_delta_to_reveal(700.0, 820.0, 0.0, 800.0), 20.0);
    }

    #[test]
    fn scroll_delta_to_reveal_top_overflow_negative() {
        assert_eq!(
            InsetsSnapshot::scroll_delta_to_reveal(50.0, 150.0, 100.0, 800.0),
            -50.0
        );
    }

    #[test]
    fn scroll_delta_to_reveal_already_visible_zero() {
        assert_eq!(
            InsetsSnapshot::scroll_delta_to_reveal(200.0, 400.0, 100.0, 800.0),
            0.0
        );
        assert_eq!(
            InsetsSnapshot::scroll_delta_to_reveal(100.0, 800.0, 100.0, 800.0),
            0.0
        );
    }
}
