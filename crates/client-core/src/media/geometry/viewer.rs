//! Physical pixels shared by rendering, input mapping and viewer window sizing.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PixelRect {
    /// Keep the outer origin fixed and reserve space for the window's frame.
    pub fn available_client_size(
        self,
        origin: (i32, i32),
        outer: (u32, u32),
        client: (u32, u32),
    ) -> (u32, u32) {
        (
            (self.right.saturating_sub(origin.0).max(1) as u32)
                .saturating_sub(outer.0.saturating_sub(client.0))
                .max(1),
            (self.bottom.saturating_sub(origin.1).max(1) as u32)
                .saturating_sub(outer.1.saturating_sub(client.1))
                .max(1),
        )
    }
}

/// Fit the picture into an output, leaving equal bars to within one pixel.
pub fn fit_rect(
    (video_width, video_height): (u32, u32),
    (output_width, output_height): (u32, u32),
) -> PixelRect {
    let video_aspect = video_width as f64 / video_height.max(1) as f64;
    let output_aspect = output_width as f64 / output_height.max(1) as f64;
    let (width, height) = if video_aspect > output_aspect {
        (
            output_width,
            (output_width as f64 / video_aspect).round() as u32,
        )
    } else {
        (
            (output_height as f64 * video_aspect).round() as u32,
            output_height,
        )
    };
    let left = output_width.saturating_sub(width) / 2;
    let top = output_height.saturating_sub(height) / 2;
    PixelRect {
        left: left as i32,
        top: top as i32,
        right: left.saturating_add(width) as i32,
        bottom: top.saturating_add(height) as i32,
    }
}

/// Rendering, input and overlays must agree on the offset below the title bar.
/// Apply the display aspect and orientation to the presentation size first.
pub fn video_rect(presentation: (u32, u32), client: (u32, u32), top: u32) -> PixelRect {
    let mut rect = fit_rect(
        presentation,
        (client.0, client.1.saturating_sub(top).max(1)),
    );
    rect.top += top as i32;
    rect.bottom += top as i32;
    rect
}

/// The video dimensions are nonzero. The title bar is inside the client area.
#[derive(Clone, Copy)]
pub struct WindowAspect {
    pub video: (u32, u32),
    pub title_height: u32,
}

impl WindowAspect {
    fn by_width(self, width: u32) -> (u32, u32) {
        let (w, h) = self.video;
        let height = (u64::from(width) * u64::from(h) + u64::from(w) / 2) / u64::from(w);
        (width, height as u32 + self.title_height)
    }

    fn by_height(self, height: u32) -> (u32, u32) {
        let (w, h) = self.video;
        let content = height.saturating_sub(self.title_height).max(1);
        let width = (u64::from(content) * u64::from(w) + u64::from(h) / 2) / u64::from(h);
        (width as u32, height)
    }

    /// Follow whichever dimension changed more. Ignore one-pixel rounding differences.
    pub fn constrain_resize(self, size: (u32, u32), last: (u32, u32)) -> Option<(u32, u32)> {
        let desired = if size.0.abs_diff(last.0) >= size.1.abs_diff(last.1) {
            self.by_width(size.0)
        } else {
            self.by_height(size.1)
        };
        (desired.0.abs_diff(size.0) > 1 || desired.1.abs_diff(size.1) > 1).then_some(desired)
    }

    /// On an aspect change, keep the width if it fits, otherwise use the work area's height.
    pub fn fit_to_work_area(self, width: u32, work: Option<PixelRect>) -> (u32, u32) {
        let desired = self.by_width(width);
        if let Some(work) = work {
            let max_width = (work.right - work.left).max(1) as u32;
            let max_height = (work.bottom - work.top).max(1) as u32;
            if desired.0 > max_width || desired.1 > max_height {
                return self.by_height(max_height);
            }
        }
        desired
    }

    /// Use one pixel per video pixel, scaling down only when space is limited.
    pub fn one_to_one(self, maximum: (u32, u32)) -> (u32, u32) {
        let (width, height) = self.video;
        let content = maximum.1.saturating_sub(self.title_height).max(1);
        let scale = 1.0_f64
            .min(maximum.0.max(1) as f64 / width.max(1) as f64)
            .min(content as f64 / height.max(1) as f64);
        (
            (width as f64 * scale).round().max(1.0) as u32,
            (height as f64 * scale).round().max(1.0) as u32 + self.title_height,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::geometry::Orientation;

    #[test]
    fn the_picture_sits_below_the_title_bar_letterboxed() {
        // 16:9 in a 16:10 client with a 40-pixel title bar: bars above and
        // below the picture, measured from the client's top.
        let rect = video_rect((1920, 1080), (1920, 1240), 40);
        assert_eq!(
            (rect.left, rect.top, rect.right, rect.bottom),
            (0, 100, 1920, 1180)
        );
        // A wider client: bars left and right.
        let rect = video_rect((1600, 1200), (2000, 1240), 40);
        assert_eq!(
            (rect.left, rect.top, rect.right, rect.bottom),
            (200, 40, 1800, 1240)
        );
    }

    #[test]
    fn rotated_picture_uses_the_turned_size_below_the_title_bar() {
        let orientation = Orientation {
            mirror: true,
            quarter_turns: 3,
        };
        let picture = orientation.turned((200, 100));
        let rect = video_rect(picture, (400, 440), 40);
        assert_eq!(
            rect,
            PixelRect {
                left: 100,
                top: 40,
                right: 300,
                bottom: 440
            }
        );
        let rect = fit_rect((16, 9), (1001, 782));
        assert_eq!((rect.top, rect.bottom), (109, 672));
    }

    #[test]
    fn aspect_resize_tracks_the_larger_change_and_tolerates_rounding() {
        let aspect = WindowAspect {
            video: (16, 9),
            title_height: 40,
        };
        assert_eq!(
            aspect.constrain_resize((1201, 700), (1100, 670)),
            Some((1201, 716))
        );
        assert_eq!(
            aspect.constrain_resize((1201, 800), (1200, 670)),
            Some((1351, 800))
        );
        assert_eq!(aspect.constrain_resize((1280, 759), (1200, 700)), None);
        assert_eq!(
            aspect.constrain_resize((1280, 758), (1200, 678)),
            Some((1280, 760))
        );
    }

    #[test]
    fn fitting_a_new_aspect_uses_work_area_height_if_needed() {
        let aspect = WindowAspect {
            video: (4, 3),
            title_height: 40,
        };
        let work = PixelRect {
            left: -1600,
            top: 100,
            right: 0,
            bottom: 1040,
        };
        assert_eq!(aspect.fit_to_work_area(800, Some(work)), (800, 640));
        assert_eq!(aspect.fit_to_work_area(1400, Some(work)), (1200, 940));
        assert_eq!(aspect.fit_to_work_area(1400, None), (1400, 1090));
    }

    #[test]
    fn one_to_one_keeps_the_origin_and_reserves_non_client_space() {
        let work = PixelRect {
            left: -1920,
            top: -100,
            right: 0,
            bottom: 980,
        };
        let room = work.available_client_size((-976, 378), (816, 602), (800, 580));
        assert_eq!(room, (960, 580));
        let aspect = WindowAspect {
            video: (1920, 1080),
            title_height: 40,
        };
        assert_eq!(aspect.one_to_one(room), (960, 580));
        assert_eq!(aspect.one_to_one((3000, 2000)), (1920, 1120));
        assert_eq!(aspect.one_to_one((960, 2000)), (960, 580));
        assert_eq!(aspect.one_to_one((3000, 310)), (480, 310));
        assert_eq!(
            work.available_client_size((0, 990), (816, 602), (800, 580)),
            (1, 1)
        );
        assert_eq!(aspect.one_to_one((1, 1)), (1, 41));
    }
}
