//! Captured viewer input in client pixels. Native backends supply their own
//! window-to-client conversion, UI hit testing, device units and button edges.
use super::RemoteInput;
use crate::media::geometry::PixelRect;
use crate::protocol::pointer::{Contact, PenPhase, PenSample, TouchPhase};
use std::collections::BTreeMap;

/// Screen ID and normalized coordinates.
pub type Position = (i32, f64, f64);

/// Local overlays and resize handles take precedence unless the remote
/// gesture has already captured the pointer. UI coordinates are logical.
pub fn hits_ui(
    point: [i32; 2],
    client: [u32; 2],
    pixels_per_point: f32,
    resize_edges: bool,
    covered: impl FnOnce([f32; 2]) -> bool,
) -> bool {
    let [x, y] = point.map(|p| p as f32 / pixels_per_point);
    if resize_edges {
        let [width, height] = client.map(|p| p as f32 / pixels_per_point);
        if x < 6.0
            || x >= width - 6.0
            || y >= height - 6.0
            || (y >= height - 12.0 && (x < 12.0 || x >= width - 12.0))
        {
            return true;
        }
    }
    covered([x, y])
}

pub fn in_picture(rect: PixelRect, [x, y]: [i32; 2]) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

/// A press must land in the picture. A drag in progress can reach its edges.
/// Look up the remote screen only for accepted points.
pub fn position(
    rect: PixelRect,
    point: [i32; 2],
    dragging: bool,
    screen: impl FnOnce() -> Option<(i32, u32, u32)>,
) -> Option<Position> {
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w <= 0 || h <= 0 || (!dragging && !in_picture(rect, point)) {
        return None;
    }
    let (screen, remote_w, remote_h) = screen()?;
    // The host rounds ratio*screen_size, so stop at its last physical pixel.
    let axis = |p: i32, len: i32, remote: u32| {
        (f64::from(p.clamp(0, len - 1)) / f64::from(len)).min(1.0 - 1.0 / f64::from(remote.max(1)))
    };
    Some((
        screen,
        axis(point[0] - rect.left, w, remote_w),
        axis(point[1] - rect.top, h, remote_h),
    ))
}

/// Return a captured cursor to the host's reported position in client pixels.
pub fn restore_position(rect: PixelRect, point: [f64; 2]) -> [f64; 2] {
    let axis = |p: f64, lo: i32, hi: i32| {
        f64::from(lo) + (p * f64::from(hi - lo)).min(f64::from((hi - lo - 1).max(0)))
    };
    [
        axis(point[0], rect.left, rect.right),
        axis(point[1], rect.top, rect.bottom),
    ]
}

/// Scale by the physical screen area, independent of encoding size and UI DPI.
pub fn cursor_scale(rect: PixelRect, remote: [u32; 2]) -> f64 {
    if remote.contains(&0) {
        return 1.0;
    }
    (f64::from((rect.right - rect.left).max(1)) * f64::from((rect.bottom - rect.top).max(1))
        / (f64::from(remote[0]) * f64::from(remote[1])))
    .sqrt()
    .max(0.5)
}

pub fn cursor_dimensions(size: [u32; 2], scale: f64, limit: u16) -> [u32; 2] {
    let scale = scale.min(f64::from(limit) / f64::from(size[0].max(size[1]).max(1)));
    size.map(|n| (f64::from(n) * scale).floor().max(1.0) as u32)
}

/// Both axes in fractional notches, positive towards the right and up.
pub fn wheel_units(x: f32, y: f32) -> Option<[i32; 2]> {
    (x.is_finite() && y.is_finite())
        .then(|| [(x * 120.0).round() as i32, (y * 120.0).round() as i32])
}

#[derive(Clone, Copy)]
pub enum MouseTarget {
    Relative,
    Absolute(Position),
    Outside,
}

impl MouseTarget {
    /// A captured mouse does not need a UI or layout query for each report.
    pub fn resolve(relative: bool, hit: impl FnOnce() -> Option<Position>) -> Self {
        if relative {
            Self::Relative
        } else {
            hit().map_or(Self::Outside, Self::Absolute)
        }
    }

    pub fn accepted(self) -> bool {
        !matches!(self, Self::Outside)
    }

    /// Preserve motion-before-edge ordering and both edges of a fast click.
    /// Releases outside the picture still go through the owner's held-button ledger.
    pub fn report(
        self,
        input: &RemoteInput,
        owner: u64,
        delta: Option<[i32; 2]>,
        edges: impl IntoIterator<Item = (u32, bool)>,
    ) {
        match (self, delta) {
            (Self::Absolute((screen, x, y)), _) => input.absolute(owner, screen, x, y),
            (Self::Relative, Some([x, y])) => input.relative(owner, x, y),
            _ => {}
        }
        for (button, down) in edges {
            if !down || self.accepted() {
                input.button(owner, button, down);
            }
        }
    }

    pub fn wheel(self, input: &RemoteInput, owner: u64, [x, y]: [i32; 2]) {
        if self.accepted() {
            self.report(input, owner, None, []);
            input.wheel(owner, x, y);
        }
    }
}

/// Stable native contact IDs become reusable wire IDs in 1..=255.
#[derive(Default)]
pub struct TouchIds(BTreeMap<u64, u8>);

pub struct TouchPoint<P> {
    pub id: u64,
    pub phase: TouchPhase,
    pub point: P,
    pub pressure: f32,
    pub orientation: u32,
}

impl TouchIds {
    fn assign(&mut self, pointer: u64) -> Option<u8> {
        if let Some(id) = self.0.get(&pointer) {
            return Some(*id);
        }
        let used: std::collections::BTreeSet<u8> = self.0.values().copied().collect();
        let id = (1..=255u8).find(|id| !used.contains(id))?;
        self.0.insert(pointer, id);
        Some(id)
    }

    /// Project a frame onto a single screen. Contacts starting outside the
    /// picture stay local for their lifetime.
    pub fn frame<P>(
        &mut self,
        points: impl IntoIterator<Item = TouchPoint<P>>,
        mut position: impl FnMut(P, bool) -> Option<Position>,
    ) -> Option<(i32, Vec<Contact>)> {
        let mut screen = None;
        let mut contacts = Vec::new();
        for point in points {
            let down = point.phase == TouchPhase::Down;
            if !down && !self.0.contains_key(&point.id) {
                continue;
            }
            let Some((s, x, y)) = position(point.point, !down) else {
                continue;
            };
            if screen.is_some_and(|screen| screen != s) {
                continue;
            }
            screen = Some(s);
            let Some(wire) = self.assign(point.id) else {
                continue;
            };
            if matches!(point.phase, TouchPhase::Up | TouchPhase::Cancel) {
                self.0.remove(&point.id);
            }
            contacts.push(Contact {
                id: u32::from(wire),
                phase: point.phase as i32,
                x: x as f32,
                y: y as f32,
                pressure: point.pressure,
                orientation: point.orientation,
                ..Default::default()
            });
        }
        Some((screen?, contacts))
    }
}

pub struct PenPoint<P> {
    pub phase: PenPhase,
    pub point: P,
    pub contact: bool,
    pub pressure: Option<f32>,
    pub tilt: [i32; 2],
    pub twist: u32,
    pub buttons: u32,
}

/// Project a history in chronological order. Hovering out of the picture
/// takes the pen out of range, even when there was no earlier sample.
pub fn pen_history<P>(
    points: impl IntoIterator<Item = PenPoint<P>>,
    mut position: impl FnMut(P, bool) -> Option<Position>,
    mut current_screen: impl FnMut() -> Option<i32>,
) -> Option<(i32, Vec<PenSample>)> {
    let mut screen = None;
    let mut samples = Vec::new();
    for point in points {
        let captured = point.contact || point.phase == PenPhase::Up;
        let (phase, s, x, y) = match position(point.point, captured) {
            Some((s, x, y)) => (point.phase, s, x, y),
            None if matches!(point.phase, PenPhase::Hover | PenPhase::Leave) => {
                let Some(s) = screen.or_else(&mut current_screen) else {
                    continue;
                };
                (PenPhase::Leave, s, 0.0, 0.0)
            }
            None => continue,
        };
        screen = Some(s);
        samples.push(PenSample {
            phase: phase as i32,
            x: x as f32,
            y: y as f32,
            pressure: point
                .pressure
                .unwrap_or(if point.contact { 0.5 } else { 0.0 }),
            tilt_x: point.tilt[0].clamp(-90, 90),
            tilt_y: point.tilt[1].clamp(-90, 90),
            twist: point.twist % 360,
            buttons: point.buttons,
            age_us: 0,
        });
    }
    Some((screen?, samples))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::remote_input::{InputEvent, MouseMode};
    use crate::media::geometry::video_rect;

    #[test]
    fn hit_testing_scales_only_the_ui_and_clamps_an_active_drag_to_the_last_pixel() {
        let client = [1200, 660];
        assert!(hits_ui([8, 100], client, 1.5, true, |_| unreachable!()));
        assert!(hits_ui([12, 647], client, 1.5, true, |_| unreachable!()));
        assert!(!hits_ui([8, 100], client, 1.5, false, |_| false));
        assert!(hits_ui([600, 360], client, 1.5, true, |p| p == [400., 240.]));
        let rect = video_rect((4, 3), (1200, 660), 60);
        let screen = || Some((7, 400, 300));
        assert_eq!(
            position(rect, [600, 360], false, screen),
            Some((7, 0.5, 0.5))
        );
        assert_eq!(restore_position(rect, [0.5, 0.5]), [600., 360.]);
        assert_eq!(restore_position(rect, [1., 1.]), [999., 659.]);
        assert_eq!(position(rect, [199, 60], false, || unreachable!()), None);
        assert_eq!(position(rect, [200, 59], false, || unreachable!()), None);
        assert_eq!(position(rect, [1000, 660], false, || unreachable!()), None);
        assert_eq!(
            position(rect, [1000, 660], true, screen),
            Some((7, 1. - 1. / 400., 1. - 1. / 300.))
        );
        assert_eq!(position(rect, [-17, -5], true, screen), Some((7, 0., 0.)));
        assert_eq!(cursor_scale(rect, [400, 300]), 2.);
        assert_eq!(cursor_scale(rect, [4000, 3000]), 0.5);
        assert_eq!(cursor_dimensions([32, 64], 2., 96), [48, 96]);
    }

    #[test]
    fn motion_precedes_button_edges_and_releases_outside_keep_their_owner() {
        let input = RemoteInput::default();
        input.set_ready(true);
        input.enable(MouseMode::Local, false).unwrap();
        input.confirm_neutral(input.activation_generation());
        let target = MouseTarget::resolve(false, || Some((7, 0.5, 0.25)));
        let outside = MouseTarget::resolve(false, || None);
        outside.report(&input, 1, None, [(1, true)]);
        outside.wheel(&input, 1, [1, 120]);
        assert!(!input.owner_holds_left(1));
        target.report(&input, 1, None, [(1, true), (1, false), (1, true)]);
        outside.report(&input, 2, None, [(1, false)]);
        assert!(input.owner_holds_left(1));
        outside.report(&input, 1, None, [(1, false)]);
        assert!(!input.owner_holds_left(1));
        assert!(matches!(
            input.lock().queue.make_contiguous(),
            [
                InputEvent::Absolute {
                    screen: 7,
                    x: 0.5,
                    y: 0.25
                },
                InputEvent::Button {
                    button: 1,
                    down: true
                },
                InputEvent::Button {
                    button: 1,
                    down: false
                },
                InputEvent::Button {
                    button: 1,
                    down: true
                },
                InputEvent::Button {
                    button: 1,
                    down: false
                },
            ]
        ));
    }

    #[test]
    fn relative_mouse_skips_hit_tests_and_precise_wheel_units_survive() {
        assert_eq!(wheel_units(f32::INFINITY, 1.), None);
        let wheel = wheel_units(-1. / 120., 1.5).unwrap();
        let input = RemoteInput::default();
        input.set_ready(true);
        input.enable(MouseMode::Remote, true).unwrap();
        input.confirm_neutral(input.activation_generation());
        let target = MouseTarget::resolve(input.relative_mode(), || unreachable!());
        target.report(&input, 3, Some([5, -2]), []);
        target.wheel(&input, 3, wheel);
        assert!(matches!(
            input.lock().queue.make_contiguous(),
            [
                InputEvent::Relative { x: 5, y: -2 },
                InputEvent::Wheel { x: -1, y: 180 }
            ]
        ));
    }

    #[test]
    fn only_touches_started_on_the_picture_are_tracked_and_released_ids_can_be_reused() {
        use TouchPhase::{Cancel, Down, Move, Up};
        let mut ids = TouchIds::default();
        let at = |id, phase, point| TouchPoint {
            id,
            phase,
            point,
            pressure: 0.75,
            orientation: 90,
        };
        let rect = video_rect((1, 1), (100, 100), 0);
        let locate = |x, captured| position(rect, [x, 50], captured, || Some((3, 100, 100)));
        let (_, first) = ids
            .frame([at(1, Down, -1), at(2, Down, 5), at(3, Down, 40)], locate)
            .unwrap();
        assert_eq!(first.iter().map(|p| p.id).collect::<Vec<_>>(), [1, 2]);
        let (screen, end) = ids
            .frame([at(1, Move, 13), at(3, Up, 105), at(2, Cancel, -1)], locate)
            .unwrap();
        assert_eq!(screen, 3);
        assert_eq!(end.len(), 2);
        assert_eq!(
            (end[0].id, end[0].x, end[0].pressure, end[0].orientation),
            (2, 0.99, 0.75, 90)
        );
        assert_eq!((end[1].id, end[1].x), (1, 0.));
        assert!(ids.frame([at(3, Move, 10)], locate).is_none());
        assert_eq!(ids.frame([at(4, Down, 10)], locate).unwrap().1[0].id, 1);
    }

    #[test]
    fn pen_up_is_captured_but_hover_outside_the_picture_becomes_leave() {
        let rect = video_rect((1, 1), (100, 100), 0);
        let locate = |x, captured| position(rect, [x, 50], captured, || Some((3, 100, 100)));
        let at = |phase, point, contact| PenPoint {
            phase,
            point,
            contact,
            pressure: None,
            tilt: [92, -95],
            twist: 405,
            buttons: 1,
        };
        let (screen, samples) = pen_history(
            [
                at(PenPhase::Down, 25, true),
                at(PenPhase::Up, 150, false),
                at(PenPhase::Hover, 150, false),
            ],
            locate,
            || unreachable!(),
        )
        .unwrap();
        assert_eq!(screen, 3);
        assert_eq!(samples.len(), 3);
        assert_eq!(
            (
                samples[0].x,
                samples[0].pressure,
                samples[0].tilt_x,
                samples[0].tilt_y,
                samples[0].twist
            ),
            (0.25, 0.5, 90, -90, 45)
        );
        assert_eq!(
            (samples[1].phase, samples[1].x),
            (PenPhase::Up as i32, 0.99)
        );
        assert_eq!(samples[2].phase, PenPhase::Leave as i32);
        let (screen, samples) =
            pen_history([at(PenPhase::Hover, -1, false)], locate, || Some(4)).unwrap();
        assert_eq!((screen, samples[0].phase), (4, PenPhase::Leave as i32));
    }
}
