//! Local viewport zoom and pan over the remote picture.
//!
//! Zooming here never asks the host to resize its desktop and never touches
//! the stream. It is a `scale + offset` between remote-normalized coordinates
//! (`0..1` across the watched screen) and screen points inside the viewer's
//! `area`: touches map through it in one direction, cursors and annotations
//! map back through it in the other.

use egui::{Pos2, Rect, Vec2, pos2};

use super::layout;

/// `1.0` is the whole picture fitted into `area` (the original letterbox).
pub const MIN_ZOOM: f32 = 1.0;
/// How far a pinch may magnify relative to fit.
pub const MAX_ZOOM: f32 = 6.0;
/// What a two-finger double tap zooms to, and zooming back out returns to fit.
pub const SMART_ZOOM: f32 = 2.5;

/// A fixed zoom choice in the operations sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoomPreset {
    Fit,
    Detail,
    Fine,
}

impl ZoomPreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::Fit => crate::i18n::viewer::viewer_t(crate::i18n::lang()).zoom_fit,
            Self::Detail => "2.5×",
            Self::Fine => "4×",
        }
    }

    pub fn factor(self) -> f32 {
        match self {
            Self::Fit => MIN_ZOOM,
            Self::Detail => SMART_ZOOM,
            Self::Fine => 4.0,
        }
    }

    pub fn matches(self, zoom: f32) -> bool {
        (zoom - self.factor()).abs() < 0.05
    }
}

/// Where the remote picture sits on the phone screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    /// Magnification relative to the fitted (letterboxed) picture.
    pub zoom: f32,
    /// The remote-normalized point (`0..1` on both axes) shown at `area`'s center.
    pub center: Pos2,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            zoom: MIN_ZOOM,
            center: pos2(0.5, 0.5),
        }
    }
}

fn axis_center(c: f32, view_len: f32, scaled_len: f32) -> f32 {
    if !(c.is_finite() && view_len > 0.0 && scaled_len > 0.0) {
        return 0.5;
    }
    let v = view_len / scaled_len;
    // Picture on screen spans [area.center - c*S, area.center + (1-c)*S].
    // - v <= 1 (S >= area): keep it covering area -> c in [v/2, 1 - v/2].
    // - v > 1  (S <  area): keep it inside area   -> c in [1 - v/2, v/2].
    if v <= 1.0 {
        let half = v * 0.5;
        c.clamp(half, 1.0 - half)
    } else {
        let half = (v * 0.5).min(1.0);
        c.clamp(1.0 - half, half)
    }
}

impl Viewport {
    pub fn is_zoomed(&self) -> bool {
        self.zoom > MIN_ZOOM + 0.005
    }

    pub fn reset(&mut self) {
        self.zoom = MIN_ZOOM;
        self.center = pos2(0.5, 0.5);
    }

    /// The fitted picture rectangle at `1×`.
    pub fn fit_rect(area: Rect, picture_size: Vec2) -> Rect {
        layout::picture_rect(area, picture_size)
    }

    /// The full (possibly zoomed) picture rectangle in screen coordinates.
    /// At `1×` this is the fitted rectangle; when zoomed it may extend past
    /// `area`, and callers draw and hit-test its intersection with `area`.
    pub fn full_rect(&self, area: Rect, picture_size: Vec2) -> Rect {
        let base = layout::picture_rect(area, picture_size);
        let s = base.size() * self.zoom;
        let min = pos2(
            area.center().x - self.center.x * s.x,
            area.center().y - self.center.y * s.y,
        );
        Rect::from_min_size(min, s)
    }

    /// Remote-normalized point under a screen position (unclamped).
    pub fn to_remote(&self, screen_pos: Pos2, area: Rect, picture_size: Vec2) -> Pos2 {
        let full = self.full_rect(area, picture_size);
        if full.width() <= 0.0 || full.height() <= 0.0 {
            return pos2(0.5, 0.5);
        }
        let d = pos2(screen_pos.x - full.left(), screen_pos.y - full.top());
        pos2(d.x / full.width(), d.y / full.height())
    }

    /// Screen position of a remote-normalized point.
    pub fn to_screen(&self, remote: Pos2, area: Rect, picture_size: Vec2) -> Pos2 {
        let full = self.full_rect(area, picture_size);
        pos2(
            full.left() + remote.x * full.width(),
            full.top() + remote.y * full.height(),
        )
    }

    /// Keep `zoom` in range and keep the picture sensibly over `area`.
    pub fn constrain(&mut self, area: Rect, picture_size: Vec2) {
        if !area.is_positive() || picture_size.x <= 0.0 || picture_size.y <= 0.0 {
            return;
        }
        if !self.zoom.is_finite() || self.zoom <= MIN_ZOOM {
            self.reset();
            return;
        }
        self.zoom = self.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if self.zoom <= MIN_ZOOM {
            self.reset();
            return;
        }
        let base = layout::picture_rect(area, picture_size);
        self.center.x = axis_center(self.center.x, area.width(), base.width() * self.zoom);
        self.center.y = axis_center(self.center.y, area.height(), base.height() * self.zoom);
    }

    /// Move the picture with the fingers by `delta` screen points.
    pub fn pan_by(&mut self, delta: Vec2, area: Rect, picture_size: Vec2) {
        if !self.is_zoomed() || !delta.is_finite() {
            return;
        }
        let base = layout::picture_rect(area, picture_size);
        let s = base.size() * self.zoom;
        self.center.x -= delta.x / s.x;
        self.center.y -= delta.y / s.y;
        self.constrain(area, picture_size);
    }

    /// Two-point pinch: the remote point at `from_screen` before scaling ends
    /// up at `to_screen` after scaling by `factor`, so pinching with a moving
    /// midpoint zooms and pans in one motion.
    pub fn pinch(
        &mut self,
        from_screen: Pos2,
        to_screen: Pos2,
        factor: f32,
        area: Rect,
        picture_size: Vec2,
    ) {
        if !area.is_positive() || !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let mut r = self.to_remote(from_screen, area, picture_size);
        r.x = r.x.clamp(0.0, 1.0);
        r.y = r.y.clamp(0.0, 1.0);
        let raw = self.zoom * factor;
        if raw <= MIN_ZOOM {
            self.reset();
            return;
        }
        self.zoom = raw.min(MAX_ZOOM);
        let base = layout::picture_rect(area, picture_size);
        let s = base.size() * self.zoom;
        self.center = pos2(
            r.x - (to_screen.x - area.center().x) / s.x,
            r.y - (to_screen.y - area.center().y) / s.y,
        );
        self.constrain(area, picture_size);
    }

    pub fn zoom_at(&mut self, pivot: Pos2, factor: f32, area: Rect, picture_size: Vec2) {
        self.pinch(pivot, pivot, factor, area, picture_size);
    }

    /// Set an absolute magnification anchored on `pivot` (used by the preset
    /// chips, which zoom around the middle of the screen or the cursor).
    pub fn set_zoom(&mut self, target: f32, pivot: Pos2, area: Rect, picture_size: Vec2) {
        if target <= MIN_ZOOM {
            self.reset();
            return;
        }
        let factor = target / self.zoom;
        self.pinch(pivot, pivot, factor, area, picture_size);
    }

    pub fn smart_zoom(&mut self, pivot: Pos2, area: Rect, picture_size: Vec2) {
        if self.is_zoomed() {
            self.reset();
        } else {
            self.set_zoom(SMART_ZOOM, pivot, area, picture_size);
        }
    }

    /// Keep a remote point (the trackpad cursor) inside a comfortable inner
    /// box of the screen, panning the viewport only once it reaches an edge.
    pub fn keep_in_view(&mut self, point_remote: Pos2, area: Rect, picture_size: Vec2) {
        if !self.is_zoomed() || !area.is_positive() {
            return;
        }
        let mx = (area.width() * 0.14)
            .clamp(28.0, 64.0)
            .min(area.width() * 0.4);
        let my = (area.height() * 0.14)
            .clamp(28.0, 64.0)
            .min(area.height() * 0.4);
        let safe = Rect::from_min_max(
            pos2(area.left() + mx, area.top() + my),
            pos2(area.right() - mx, area.bottom() - my),
        );
        let p = self.to_screen(point_remote, area, picture_size);
        let d = safe.clamp(p) - p;
        if d != Vec2::ZERO {
            self.pan_by(d, area, picture_size);
        }
    }

    /// What to pass to `painter().image(texture, screen_rect, uv, ..)`: only
    /// the visible part of the picture is painted, so offscreen texture is
    /// neither drawn outside `area` nor stretched.
    pub fn draw_quad(&self, area: Rect, picture_size: Vec2) -> Option<(Rect, Rect)> {
        if picture_size.x <= 0.0 || picture_size.y <= 0.0 {
            return None;
        }
        let full = self.full_rect(area, picture_size);
        let vis = full.intersect(area);
        if !(vis.width() > 0.0
            && vis.height() > 0.0
            && vis.width().is_finite()
            && vis.height().is_finite())
        {
            return None;
        }
        let u0 = ((vis.left() - full.left()) / full.width()).clamp(0.0, 1.0);
        let v0 = ((vis.top() - full.top()) / full.height()).clamp(0.0, 1.0);
        let u1 = ((vis.right() - full.left()) / full.width()).clamp(0.0, 1.0);
        let v1 = ((vis.bottom() - full.top()) / full.height()).clamp(0.0, 1.0);
        Some((vis, Rect::from_min_max(pos2(u0, v0), pos2(u1, v1))))
    }
}

/// Helper for callers mapping a point in `area` to normalized `0..1` with a
/// tiny margin from `1.0` (the wire drops `x >= 1.0` or `y >= 1.0`).
pub fn wire_unit(full: Rect, at: Pos2) -> (f64, f64) {
    if full.width() <= 0.0 || full.height() <= 0.0 {
        return (0.5, 0.5);
    }
    (
        f64::from(((at.x - full.left()) / full.width()).clamp(0.0, 0.999_999)),
        f64::from(((at.y - full.top()) / full.height()).clamp(0.0, 0.999_999)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;

    fn area(w: f32, h: f32) -> Rect {
        Rect::from_min_size(Pos2::ZERO, vec2(w, h))
    }

    #[test]
    fn default_is_fit_centered_and_1x_has_no_drift() {
        let a = area(400.0, 800.0);
        let size = vec2(1920.0, 1080.0);
        let v = Viewport::default();
        assert_eq!(v.full_rect(a, size), layout::picture_rect(a, size));
        assert_eq!(v.to_screen(pos2(0.5, 0.5), a, size), a.center());
        let mut panned = v;
        panned.pan_by(vec2(40.0, 30.0), a, size);
        assert_eq!(panned, v, "1× must stay fitted, not drift into letterbox");
    }

    #[test]
    fn pinch_keeps_anchor_fixed_and_moving_pivot_pans_with_zoom() {
        let a = area(400.0, 800.0);
        let size = vec2(1920.0, 1080.0);
        let mut v = Viewport::default();
        let pivot = pos2(260.0, 410.0);
        let r_before = v.to_remote(pivot, a, size);
        v.pinch(pivot, pivot, 2.0, a, size);
        let after = v.to_screen(r_before, a, size);
        assert!(
            (after.x - pivot.x).abs() < 0.01 && (after.y - pivot.y).abs() < 0.01,
            "{after:?}"
        );
        // Now move the fingers' midpoint 50pt right while scaling 1.2×: the
        // remote point under the old midpoint follows the fingers to mid+50.
        let from = pos2(220.0, 400.0);
        let to = pos2(270.0, 420.0);
        let r_anchor = v.to_remote(from, a, size);
        v.pinch(from, to, 1.2, a, size);
        let landed = v.to_screen(r_anchor, a, size);
        assert!(
            (landed.x - to.x).abs() < 0.01 && (landed.y - to.y).abs() < 0.01,
            "{landed:?}"
        );
    }

    #[test]
    fn pan_moves_content_by_exact_screen_delta_and_stops_at_bounds() {
        let a = area(400.0, 800.0);
        let size = vec2(1920.0, 1080.0);
        let mut v = Viewport::default();
        v.set_zoom(3.0, a.center(), a, size);
        let r = pos2(0.5, 0.5);
        let s0 = v.to_screen(r, a, size);
        v.pan_by(vec2(30.0, -45.0), a, size);
        let s1 = v.to_screen(r, a, size);
        assert!((s1 - s0 - vec2(30.0, -45.0)).length() < 0.01);
        // Drag far past the edge: the picture must still cover the screen width.
        v.pan_by(vec2(100_000.0, 0.0), a, size);
        let full = v.full_rect(a, size);
        assert!(
            full.left() <= a.left() + 0.01 && full.right() >= a.right() - 0.01,
            "{full:?}"
        );
    }

    #[test]
    fn zooming_all_the_way_out_and_smart_zoom_return_to_exact_fit() {
        let a = area(411.0, 891.0);
        let size = vec2(1920.0, 1080.0);
        let mut v = Viewport::default();
        v.smart_zoom(pos2(150.0, 430.0), a, size);
        assert!((v.zoom - SMART_ZOOM).abs() < 1e-4);
        assert!(v.is_zoomed());
        v.smart_zoom(a.center(), a, size);
        assert_eq!(v, Viewport::default());
        v.set_zoom(2.0, a.center(), a, size);
        v.zoom_at(a.center(), 0.2, a, size);
        assert_eq!(v, Viewport::default());
    }

    #[test]
    fn portrait_band_can_slide_but_never_leaves_the_screen_vertically() {
        let a = area(400.0, 800.0);
        let size = vec2(1920.0, 1080.0);
        // Fit is 400×225; at 2× height is 450 < 800.
        let mut v = Viewport {
            zoom: 2.0,
            center: pos2(0.5, 0.2),
        };
        v.constrain(a, size);
        assert!(
            (v.center.y - 0.2).abs() < 1e-4,
            "band position is free inside bounds: {:?}",
            v.center
        );
        v.pan_by(vec2(0.0, -100_000.0), a, size);
        let full = v.full_rect(a, size);
        assert!(
            full.top() >= a.top() - 0.01 && full.bottom() <= a.bottom() + 0.01,
            "{full:?}"
        );
    }

    #[test]
    fn keep_in_view_pulls_a_cursor_near_the_edge_into_the_safe_box() {
        let a = area(800.0, 450.0);
        let size = vec2(1920.0, 1080.0);
        let mut v = Viewport {
            zoom: 3.0,
            center: pos2(0.5, 0.5),
        };
        v.constrain(a, size);
        v.keep_in_view(pos2(0.85, 0.85), a, size);
        let s = v.to_screen(pos2(0.85, 0.85), a, size);
        assert!(s.x <= a.right() - 55.0 && s.y <= a.bottom() - 55.0, "{s:?}");
        // Even a point almost on the picture edge stays visible on screen.
        v.keep_in_view(pos2(0.98, 0.98), a, size);
        let edge = v.to_screen(pos2(0.98, 0.98), a, size);
        assert!(
            edge.x < a.right() - 10.0 && edge.y < a.bottom() - 10.0,
            "{edge:?}"
        );
        assert!(edge.x >= a.left() && edge.y >= a.top(), "{edge:?}");
    }

    #[test]
    fn draw_quad_matches_full_rect_when_fitted_and_crops_uv_when_zoomed() {
        let a = area(400.0, 800.0);
        let size = vec2(1920.0, 1080.0);
        let mut v = Viewport::default();
        let (rect, uv) = v.draw_quad(a, size).unwrap();
        assert_eq!(rect, v.full_rect(a, size));
        assert_eq!(uv.min, Pos2::ZERO);
        assert_eq!(uv.max, pos2(1.0, 1.0));
        v.set_zoom(2.0, a.center(), a, size);
        let (rect, uv) = v.draw_quad(a, size).unwrap();
        assert_eq!(rect, v.full_rect(a, size).intersect(a));
        assert!(uv.min.x > 0.2 && uv.max.x < 0.8);
    }

    #[test]
    fn wire_unit_never_emits_one_point_zero() {
        let r = Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0));
        let (x, y) = wire_unit(r, pos2(100.0, 100.0));
        assert!(x > 0.99 && x < 1.0 && y > 0.99 && y < 1.0);
        assert_eq!(wire_unit(r, pos2(-10.0, -10.0)), (0.0, 0.0));
    }
}
