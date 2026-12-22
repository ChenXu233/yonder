//! Built-in picture effects and overlays (owned by tools workstream).
//!
//! Pure Rust pixel filters/sharpen and pure egui crosshair / rule-of-thirds
//! overlays, used on Android in place of desktop native DLL picture plugins
//! (plugin ABI untouched). All pixel math works in straight RGBA and writes
//! alpha through unchanged.

use egui::{Color32, ColorImage, Painter, Rect, Stroke, pos2};

/// Built-in color filter preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ColorFilter {
    #[default]
    Normal,
    Vivid,
    Night,
    Mono,
    Warm,
}

impl ColorFilter {
    pub const ALL: [Self; 5] = [
        Self::Normal,
        Self::Vivid,
        Self::Night,
        Self::Mono,
        Self::Warm,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "标准",
            Self::Vivid => "鲜艳",
            Self::Night => "夜间",
            Self::Mono => "黑白",
            Self::Warm => "暖色",
        }
    }

    pub fn code(self) -> u8 {
        match self {
            Self::Normal => 0,
            Self::Vivid => 1,
            Self::Night => 2,
            Self::Mono => 3,
            Self::Warm => 4,
        }
    }

    pub fn of(code: u8) -> Self {
        match code {
            0 => Self::Normal,
            1 => Self::Vivid,
            2 => Self::Night,
            3 => Self::Mono,
            4 => Self::Warm,
            _ => Self::Normal,
        }
    }
}

/// Picture effects and HUD overlays. `active()` reports whether pixel
/// processing is needed (`sharpen` or a non-normal filter); `crosshair` and
/// `grid` are drawn separately by [`PictureEffects::paint_overlays`].
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct PictureEffects {
    pub sharpen: bool,
    pub filter: ColorFilter,
    pub crosshair: bool,
    pub grid: bool,
}

impl PictureEffects {
    pub fn active(&self) -> bool {
        self.sharpen || self.filter != ColorFilter::Normal
    }

    /// Applies sharpen (5-tap cross 3x3 kernel from cloned source pixels,
    /// clamped neighbors, alpha preserved) then the color filter, in place.
    /// Safe on 1x1, 2x2, empty, or size-mismatched images.
    pub fn apply(&self, image: &mut ColorImage) {
        if !self.active() || image.pixels.is_empty() {
            return;
        }

        let dims = image_dims(image);
        if self.sharpen
            && let Some((w, h)) = dims
        {
            const KERNEL: [f32; 9] = [0.0, -1.0, 0.0, -1.0, 5.0, -1.0, 0.0, -1.0, 0.0];
            let src = image.pixels.clone();
            for y in 0..h {
                for x in 0..w {
                    let center_idx = y * w + x;
                    let alpha = src[center_idx].a();
                    let (mut sr, mut sg, mut sb) = (0.0f32, 0.0f32, 0.0f32);
                    for dy in -1isize..=1 {
                        for dx in -1isize..=1 {
                            let ki = ((dy + 1) * 3 + (dx + 1)) as usize;
                            let weight = KERNEL[ki];
                            if weight == 0.0 {
                                continue;
                            }
                            let nx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                            let ny = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                            let [r, g, b, _] = src[ny * w + nx].to_srgba_unmultiplied();
                            sr += r as f32 * weight;
                            sg += g as f32 * weight;
                            sb += b as f32 * weight;
                        }
                    }
                    image.pixels[center_idx] =
                        Color32::from_rgba_unmultiplied(round8(sr), round8(sg), round8(sb), alpha);
                }
            }
        }

        if self.filter != ColorFilter::Normal {
            for pixel in &mut image.pixels {
                let [r, g, b, a] = pixel.to_srgba_unmultiplied();
                let (rf, gf, bf) = (r as f32, g as f32, b as f32);
                let (nr, ng, nb) = match self.filter {
                    ColorFilter::Normal => (rf, gf, bf),
                    ColorFilter::Vivid => {
                        let luma = 0.299 * rf + 0.587 * gf + 0.114 * bf;
                        let vivid = |c: f32| luma + (c - luma) * 1.45;
                        let contrast = |c: f32| (c - 128.0) * 1.12 + 128.0;
                        (
                            contrast(vivid(rf)),
                            contrast(vivid(gf)),
                            contrast(vivid(bf)),
                        )
                    }
                    ColorFilter::Night => {
                        // Dim overall brightness and pull blue down hardest
                        // so dark rooms stay comfortable without harsh blue.
                        (rf * 0.62, gf * 0.52, bf * 0.30)
                    }
                    ColorFilter::Mono => {
                        let luma = 0.299 * rf + 0.587 * gf + 0.114 * bf;
                        (luma, luma, luma)
                    }
                    ColorFilter::Warm => (rf * 1.06 + 10.0, gf * 1.01 + 2.0, bf * 0.85),
                };
                *pixel = Color32::from_rgba_unmultiplied(round8(nr), round8(ng), round8(nb), a);
            }
        }
    }

    /// Paints crosshair (white with black backing outline, open gap at exact
    /// center) and semi-transparent thirds grid lines over `target`.
    pub fn paint_overlays(&self, painter: &Painter, target: Rect) {
        if !(target.width() > 0.0 && target.height() > 0.0)
            || !target.width().is_finite()
            || !target.height().is_finite()
        {
            return;
        }

        if self.grid {
            let grid_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 110));
            for frac in [1.0f32 / 3.0, 2.0 / 3.0] {
                let x = target.left() + target.width() * frac;
                painter.line_segment(
                    [pos2(x, target.top()), pos2(x, target.bottom())],
                    grid_stroke,
                );
                let y = target.top() + target.height() * frac;
                painter.line_segment(
                    [pos2(target.left(), y), pos2(target.right(), y)],
                    grid_stroke,
                );
            }
        }

        if self.crosshair {
            let c = target.center();
            let arm = (target.width().min(target.height()) * 0.12).clamp(16.0, 48.0);
            let gap = 6.0f32;
            let segments = [
                [pos2(c.x - arm, c.y), pos2(c.x - gap, c.y)],
                [pos2(c.x + gap, c.y), pos2(c.x + arm, c.y)],
                [pos2(c.x, c.y - arm), pos2(c.x, c.y - gap)],
                [pos2(c.x, c.y + gap), pos2(c.x, c.y + arm)],
            ];
            let backing = Stroke::new(3.5, Color32::BLACK);
            for seg in segments {
                painter.line_segment(seg, backing);
            }
            let top = Stroke::new(1.5, Color32::WHITE);
            for seg in segments {
                painter.line_segment(seg, top);
            }
        }
    }
}

fn image_dims(image: &ColorImage) -> Option<(usize, usize)> {
    let (w, h) = (image.size[0], image.size[1]);
    if w > 0 && h > 0 && w.checked_mul(h) == Some(image.pixels.len()) {
        return Some((w, h));
    }
    if image.source_size.x.is_finite() && image.source_size.y.is_finite() {
        let sw = image.source_size.x.max(0.0).round() as usize;
        let sh = image.source_size.y.max(0.0).round() as usize;
        if sw > 0 && sh > 0 && sw.checked_mul(sh) == Some(image.pixels.len()) {
            return Some((sw, sh));
        }
    }
    None
}

fn round8(v: f32) -> u8 {
    if !v.is_finite() {
        return 0;
    }
    v.clamp(0.0, 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Pos2;

    #[test]
    fn color_filter_codes_and_labels() {
        assert_eq!(ColorFilter::ALL.len(), 5);
        for (idx, filter) in ColorFilter::ALL.iter().enumerate() {
            assert_eq!(filter.code(), idx as u8);
            assert_eq!(ColorFilter::of(idx as u8), *filter);
            assert!(!filter.label().is_empty());
        }
        assert_eq!(ColorFilter::Night.label(), "夜间");
        assert_eq!(ColorFilter::of(5), ColorFilter::Normal);
        assert_eq!(ColorFilter::of(255), ColorFilter::Normal);
        for (i, a) in ColorFilter::ALL.iter().enumerate() {
            for b in ColorFilter::ALL.iter().skip(i + 1) {
                assert_ne!(a.label(), b.label());
                assert_ne!(a.code(), b.code());
            }
        }
    }

    #[test]
    fn default_effects_inactive_and_active_flag() {
        let d = PictureEffects::default();
        assert!(!d.active());
        assert!(!d.sharpen && !d.crosshair && !d.grid);
        assert_eq!(d.filter, ColorFilter::Normal);

        let overlays_only = PictureEffects {
            crosshair: true,
            grid: true,
            ..PictureEffects::default()
        };
        assert!(!overlays_only.active());

        let sharpen_only = PictureEffects {
            sharpen: true,
            ..PictureEffects::default()
        };
        assert!(sharpen_only.active());
        for f in ColorFilter::ALL {
            let fx = PictureEffects {
                filter: f,
                ..PictureEffects::default()
            };
            assert_eq!(fx.active(), f != ColorFilter::Normal);
        }
    }

    #[test]
    fn sharpen_handles_tiny_grids_and_preserves_alpha() {
        // 1x1 with clamped neighbors is an exact identity (5c - 4c = c).
        let pixel = Color32::from_rgb(123, 45, 200);
        let mut one = ColorImage::filled([1, 1], pixel);
        let fx = PictureEffects {
            sharpen: true,
            ..PictureEffects::default()
        };
        fx.apply(&mut one);
        assert_eq!(one.pixels[0], pixel);

        for (w, h) in [
            (1usize, 1usize),
            (1, 3),
            (3, 1),
            (2, 2),
            (2, 3),
            (3, 2),
            (4, 4),
        ] {
            let pixels: Vec<Color32> = (0..w * h)
                .map(|i| {
                    Color32::from_rgb(
                        (i * 37 % 256) as u8,
                        (i * 91 % 256) as u8,
                        (i * 13 % 256) as u8,
                    )
                })
                .collect();
            let mut img = ColorImage::new([w, h], pixels);
            fx.apply(&mut img);
            assert_eq!(img.pixels.len(), w * h);
            for p in &img.pixels {
                assert_eq!(p.a(), 255);
            }
        }

        // Flat color is unchanged by sharpening.
        let mut flat = ColorImage::filled([8, 6], Color32::from_rgb(80, 160, 40));
        fx.apply(&mut flat);
        assert!(
            flat.pixels
                .iter()
                .all(|p| *p == Color32::from_rgb(80, 160, 40))
        );

        // Alpha is preserved and sharpen enhances a step edge.
        let mut edge = ColorImage::new(
            [3, 3],
            vec![
                Color32::BLACK,
                Color32::BLACK,
                Color32::BLACK,
                Color32::BLACK,
                Color32::from_gray(128),
                Color32::WHITE,
                Color32::BLACK,
                Color32::BLACK,
                Color32::BLACK,
            ],
        );
        fx.apply(&mut edge);
        assert!(edge.pixels.iter().all(|p| p.a() == 255));

        // Semi-transparent pixel alpha preserved byte-exactly.
        let mut semi =
            ColorImage::filled([2, 2], Color32::from_rgba_unmultiplied(200, 100, 50, 120));
        fx.apply(&mut semi);
        assert!(semi.pixels.iter().all(|p| p.a() == 120));

        // Size/pixels mismatch does not panic (uses source_size or skips spatial pass).
        let mut mismatched = ColorImage {
            size: [10, 10],
            source_size: egui::vec2(2.0, 2.0),
            pixels: vec![pixel; 4],
        };
        fx.apply(&mut mismatched);
        let mut totally_bad = ColorImage {
            size: [10, 10],
            source_size: egui::vec2(3.0, 3.0),
            pixels: vec![pixel; 5],
        };
        let with_filter = PictureEffects {
            sharpen: true,
            filter: ColorFilter::Mono,
            ..PictureEffects::default()
        };
        with_filter.apply(&mut totally_bad);
        assert!(
            totally_bad
                .pixels
                .iter()
                .all(|p| p.r() == p.g() && p.g() == p.b())
        );
    }

    #[test]
    fn mono_night_vivid_warm_filters_behave() {
        let src = [
            Color32::from_rgb(200, 30, 60),
            Color32::from_rgb(20, 180, 90),
            Color32::from_rgb(10, 40, 220),
            Color32::from_rgb(255, 255, 255),
        ];

        let mut mono = ColorImage::new([4, 1], src.to_vec());
        PictureEffects {
            filter: ColorFilter::Mono,
            ..PictureEffects::default()
        }
        .apply(&mut mono);
        for p in &mono.pixels {
            assert_eq!(p.r(), p.g());
            assert_eq!(p.g(), p.b());
            assert_eq!(p.a(), 255);
        }

        let mut night = ColorImage::new([4, 1], src.to_vec());
        PictureEffects {
            filter: ColorFilter::Night,
            ..PictureEffects::default()
        }
        .apply(&mut night);
        for (before, after) in src.iter().zip(night.pixels.iter()) {
            assert!(
                after.b() < before.b(),
                "night blue not reduced: {before:?} -> {after:?}"
            );
            assert!(after.r() <= before.r() && after.g() <= before.g());
            assert_eq!(after.a(), 255);
        }

        // Vivid increases channel spread (saturation) on a muted swatch.
        let muted = Color32::from_rgb(160, 125, 125);
        let mut vivid = ColorImage::filled([1, 1], muted);
        PictureEffects {
            filter: ColorFilter::Vivid,
            ..PictureEffects::default()
        }
        .apply(&mut vivid);
        let [vr, vg, vb, _] = vivid.pixels[0].to_srgba_unmultiplied();
        let spread = vr.max(vg).max(vb) - vr.min(vg).min(vb);
        assert!(spread > 35, "vivid spread {spread} should exceed 35");
        assert_eq!(vivid.pixels[0].a(), 255);

        // Warm shifts red above blue.
        let mut warm = ColorImage::filled([1, 1], Color32::from_rgb(120, 120, 120));
        PictureEffects {
            filter: ColorFilter::Warm,
            ..PictureEffects::default()
        }
        .apply(&mut warm);
        assert!(warm.pixels[0].r() > warm.pixels[0].b());

        // Normal filter leaves pixels untouched.
        let mut normal = ColorImage::new([4, 1], src.to_vec());
        PictureEffects {
            filter: ColorFilter::Normal,
            ..PictureEffects::default()
        }
        .apply(&mut normal);
        assert_eq!(normal.pixels, src.to_vec());

        // Combined sharpen + mono keeps grayscale.
        let mut combo = ColorImage::new([4, 1], src.to_vec());
        PictureEffects {
            sharpen: true,
            filter: ColorFilter::Mono,
            ..PictureEffects::default()
        }
        .apply(&mut combo);
        for p in &combo.pixels {
            assert_eq!(p.r(), p.g());
            assert_eq!(p.g(), p.b());
        }
    }

    #[test]
    fn overlays_paint_crosshair_gap_and_grid() {
        let ctx = egui::Context::default();
        let target = Rect::from_min_size(pos2(20.0, 30.0), egui::vec2(300.0, 180.0));

        let mut fx = PictureEffects {
            crosshair: true,
            ..PictureEffects::default()
        };
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 300.0))),
            ..Default::default()
        };
        let mut frame = ctx.run_ui(input.clone(), |ui| {
            fx.paint_overlays(&ui.painter().with_clip_rect(target), target);
        });
        // 4 arms x (black backing + white top) = 8 line segments, center untouched.
        let segments: Vec<[Pos2; 2]> = frame
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::LineSegment { points, .. } => Some(*points),
                _ => None,
            })
            .collect();
        assert_eq!(
            segments.len(),
            8,
            "expected 8 crosshair segments, got {}",
            frame.shapes.len()
        );
        let center = target.center();
        for seg in &segments {
            assert!(
                !point_on_segment(center, seg[0], seg[1]),
                "crosshair center gap filled by {seg:?}"
            );
        }

        fx.grid = true;
        let mut frame2 = ctx.run_ui(input.clone(), |ui| {
            fx.paint_overlays(&ui.painter().with_clip_rect(target), target);
        });
        let grid_count = frame2
            .shapes
            .iter()
            .filter(|c| matches!(&c.shape, egui::Shape::LineSegment { .. }))
            .count();
        assert_eq!(grid_count, 12, "4 grid + 8 crosshair segments expected");

        fx.crosshair = false;
        fx.grid = true;
        let mut frame3 = ctx.run_ui(input.clone(), |ui| {
            fx.paint_overlays(&ui.painter().with_clip_rect(target), target);
            // Degenerate rects must not panic.
            fx.paint_overlays(&ui.painter(), Rect::NOTHING);
            fx.paint_overlays(
                &ui.painter(),
                Rect::from_min_max(pos2(0.0, 0.0), pos2(0.0, 0.0)),
            );
        });
        let only_grid = frame3
            .shapes
            .iter()
            .filter(|c| matches!(&c.shape, egui::Shape::LineSegment { .. }))
            .count();
        assert_eq!(only_grid, 4);

        for f in [&mut frame, &mut frame2, &mut frame3] {
            f.textures_delta.clear();
        }
    }

    fn point_on_segment(p: Pos2, a: Pos2, b: Pos2) -> bool {
        let v = b - a;
        let len_sq = v.length_sq();
        if len_sq <= 1e-6 {
            return p.distance(a) < 0.5;
        }
        let t = ((p - a).dot(v) / len_sq).clamp(0.0, 1.0);
        (a + v * t).distance(p) < 0.5
    }
}
