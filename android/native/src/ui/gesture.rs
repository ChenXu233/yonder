//! What a finger on the remote picture does to the host's desktop.
//!
//! Two ways to drive, the way every remote-control client on a phone settles
//! it. **直接触控** puts the host's pointer wherever the finger lands, so a tap
//! is a click *there*: the mode for a desktop laid out for a mouse. **触控板**
//! leaves the pointer where it was and moves it by the finger's delta, so the
//! finger never covers what it is aiming at: the mode for small targets.
//!
//! Both speak the gestures a desktop expects:
//!
//! | gesture | 直接触控 | 触控板 |
//! |---|---|---|
//! | 一指轻点 | 左键单击 | 左键单击 |
//! | 一指拖动 | 按住左键拖动 | 移动光标（不按键） |
//! | 长按不动 | 右键单击 | 按住左键，可拖动 |
//! | 双指滑动 | 滚轮 | 滚轮 |
//! | 双指轻点 | 右键单击 | 右键单击 |
//!
//! The rules live here rather than in the viewer, so they can be checked
//! without a device (and the preview tool renders the same module), and the
//! picture is only ever asked for points.

use egui::{Pos2, Vec2};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// How far a finger may wander and still count as a tap, in points.
pub const TAP_SLOP: f32 = 12.0;
/// How long a finger stays put before it becomes the long-press gesture.
pub const LONG_PRESS: Duration = Duration::from_millis(450);
/// Trackpad gain: the pointer travels further than the finger, because the
/// picture is scaled down and everything in it is smaller than a fingertip.
pub const TRACKPAD_GAIN: f32 = 1.6;
/// Wheel units (1/120 of a notch) per point of two-finger travel.
pub const WHEEL_UNITS_PER_POINT: f32 = 3.0;

/// The wire's mouse buttons (`src/protocol/input.rs`).
pub const LEFT: u32 = 1;
pub const RIGHT: u32 = 2;

/// How a finger drives the host's pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The pointer goes where the finger lands.
    Direct,
    /// The pointer keeps its place; the finger moves it by its delta.
    Trackpad,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Direct => "直接触控",
            Mode::Trackpad => "触控板",
        }
    }
    /// The word for the button that switches to the other mode.
    pub fn hint(self) -> &'static str {
        match self {
            Mode::Direct => "切换到触控板",
            Mode::Trackpad => "切换到直接触控",
        }
    }
    pub fn other(self) -> Mode {
        match self {
            Mode::Direct => Mode::Trackpad,
            Mode::Trackpad => Mode::Direct,
        }
    }
    pub fn code(self) -> bool {
        self == Mode::Trackpad
    }
    pub fn of(trackpad: bool) -> Mode {
        if trackpad {
            Mode::Trackpad
        } else {
            Mode::Direct
        }
    }
}

/// One thing to tell the host.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// The pointer, normalized to the picture — and the picture is the screen.
    Move { x: f64, y: f64 },
    /// A button, held or let go.
    Button { button: u32, down: bool },
    /// Both axes, in 1/120 of a notch.
    Wheel { dx: i32, dy: i32 },
}

#[derive(Debug)]
struct Finger {
    start: Pos2,
    last: Pos2,
    at: Instant,
    moved: bool,
}

/// One finger's claim on the pointer: a click waiting to happen, a drag under
/// way, or a button already held.
#[derive(Debug)]
struct Press {
    id: u64,
    at: Instant,
    /// The finger went past [`TAP_SLOP`]: a drag, not a tap.
    dragging: bool,
    left_down: bool,
    /// The long press already fired; the release must not click again.
    spent: bool,
}

/// Two fingers, scrolling.
#[derive(Debug)]
struct Scroll {
    last: Pos2,
    rest: Vec2,
    start: Pos2,
    can_tap: bool,
    at: Instant,
}

#[derive(Debug)]
pub struct Gesture {
    mode: Mode,
    /// The trackpad pointer, normalized to the picture.
    cursor: Pos2,
    fingers: BTreeMap<u64, Finger>,
    press: Option<Press>,
    scroll: Option<Scroll>,
}

impl Default for Gesture {
    fn default() -> Self {
        Self {
            mode: Mode::Direct,
            cursor: Pos2::new(0.5, 0.5),
            fingers: BTreeMap::new(),
            press: None,
            scroll: None,
        }
    }
}

impl Gesture {
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Switch modes with nothing held: a finger that went down under one set
    /// of rules must not lift under the other.
    pub fn set_mode(&mut self, mode: Mode) -> Vec<Action> {
        if self.mode == mode {
            return Vec::new();
        }
        let out = self.release();
        self.mode = mode;
        out
    }

    /// The trackpad pointer, normalized. Drawn so a finger knows where it
    /// aims.
    pub fn cursor(&self) -> Pos2 {
        self.cursor
    }

    /// A physical mouse moved the same pointer used by the trackpad.
    pub fn set_cursor(&mut self, at: Pos2) {
        self.cursor = at;
    }

    pub fn active(&self) -> bool {
        !self.fingers.is_empty()
    }

    /// Let go of everything this gesture is holding and forget the contacts.
    pub fn release(&mut self) -> Vec<Action> {
        self.fingers.clear();
        self.scroll = None;
        let mut out = Vec::new();
        if let Some(press) = self.press.take()
            && press.left_down
        {
            out.push(Action::Button {
                button: LEFT,
                down: false,
            });
        }
        self.press = None;
        out
    }

    pub fn down(&mut self, id: u64, at: Pos2, size: Vec2, now: Instant) -> Vec<Action> {
        self.fingers.insert(
            id,
            Finger {
                start: at,
                last: at,
                at: now,
                moved: false,
            },
        );
        let mut out = Vec::new();
        match self.fingers.len() {
            1 => {
                // Aim immediately, but wait for a tap or drag before pressing.
                if self.mode == Mode::Direct {
                    let (x, y) = unit(at, size);
                    out.push(Action::Move { x, y });
                }
                self.press = Some(Press {
                    id,
                    at: now,
                    dragging: false,
                    left_down: false,
                    spent: false,
                });
            }
            2 => {
                // A drag or long press has already used the first contact.
                let press = self.press.take();
                let can_tap = self.mode == Mode::Trackpad
                    || press.as_ref().is_some_and(|p| !p.left_down && !p.spent);
                if press.is_some_and(|p| p.left_down) {
                    out.push(Action::Button {
                        button: LEFT,
                        down: false,
                    });
                }
                if let Some(middle) = self.middle() {
                    self.scroll = Some(Scroll {
                        last: middle,
                        rest: Vec2::ZERO,
                        start: middle,
                        can_tap,
                        at: now,
                    });
                }
            }
            _ => {}
        }
        out
    }

    pub fn moved(&mut self, id: u64, at: Pos2, size: Vec2, _now: Instant) -> Vec<Action> {
        let Some(finger) = self.fingers.get_mut(&id) else {
            return Vec::new();
        };
        let before = finger.last;
        finger.last = at;
        finger.moved = finger.moved || finger.start.distance(at) > TAP_SLOP;
        let moved = finger.moved;
        // Every finger, after this one moved: two fingers scroll by their
        // middle.
        let middle = self.middle();
        let mut out = Vec::new();
        if let Some(scroll) = self.scroll.as_mut() {
            if self.mode == Mode::Direct && self.fingers.len() < 2 {
                return out;
            }
            let Some(middle) = middle else {
                return out;
            };
            if scroll.start.distance(middle) > TAP_SLOP {
                scroll.can_tap = false;
            } else if self.mode == Mode::Direct && scroll.can_tap {
                // Keep the full delta until a tap can no longer become a right click.
                return out;
            }
            let delta = middle - scroll.last;
            scroll.last = middle;
            // Fingers carry the page with them, the way a touch screen scrolls:
            // dragging up reveals what is below, which is a wheel turned down.
            scroll.rest += delta * WHEEL_UNITS_PER_POINT;
            let dx = scroll.rest.x.trunc();
            let dy = scroll.rest.y.trunc();
            if dx != 0.0 || dy != 0.0 {
                scroll.rest -= Vec2::new(dx, dy);
                out.push(Action::Wheel {
                    dx: dx as i32,
                    dy: dy as i32,
                });
            }
            return out;
        }
        if let Some(press) = self.press.as_mut()
            && press.id == id
        {
            press.dragging = moved;
            if self.mode == Mode::Direct && !press.spent && !press.left_down {
                // Keep the drag anchored where the finger landed despite jitter.
                if !moved {
                    return out;
                }
                press.left_down = true;
                out.push(Action::Button {
                    button: LEFT,
                    down: true,
                });
            }
        }
        match self.mode {
            Mode::Direct => {
                let (x, y) = unit(at, size);
                out.push(Action::Move { x, y });
            }
            Mode::Trackpad => {
                self.aim(at - before, size);
                out.push(Action::Move {
                    x: f64::from(self.cursor.x),
                    y: f64::from(self.cursor.y),
                });
            }
        }
        out
    }

    pub fn up(&mut self, id: u64, at: Pos2, size: Vec2, now: Instant) -> Vec<Action> {
        let Some(finger) = self.fingers.remove(&id) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if self.scroll.is_some() {
            // The scroll lasts while any finger of it is still down; the last
            // one to lift ends it. A two-finger tap that never travelled is a
            // right click, the gesture a laptop's trackpad teaches.
            if self.fingers.is_empty() {
                let scroll = self.scroll.take().expect("a scroll was just seen");
                self.press = None;
                if scroll.can_tap && now.duration_since(scroll.at) < LONG_PRESS {
                    let (x, y) = match self.mode {
                        Mode::Direct => unit(scroll.start, size),
                        Mode::Trackpad => (f64::from(self.cursor.x), f64::from(self.cursor.y)),
                    };
                    out.push(Action::Move { x, y });
                    out.extend(click(RIGHT));
                }
            }
            return out;
        }
        let Some(press) = self.press.take() else {
            return out;
        };
        if press.id != id {
            self.press = Some(press);
            return out;
        }
        let quick = !finger.moved && now.duration_since(press.at) < LONG_PRESS;
        match self.mode {
            Mode::Direct => {
                if press.spent {
                    return out;
                }
                let (x, y) = unit(at, size);
                out.push(Action::Move { x, y });
                if press.left_down {
                    out.push(Action::Button {
                        button: LEFT,
                        down: false,
                    });
                } else {
                    // The lift can arrive before the frame that ticks the long press.
                    out.extend(click(if quick { LEFT } else { RIGHT }));
                }
            }
            Mode::Trackpad => {
                if press.left_down {
                    // The long press armed a drag; the release drops it.
                    out.push(Action::Button {
                        button: LEFT,
                        down: false,
                    });
                } else if quick && !press.spent {
                    out.push(Action::Move {
                        x: f64::from(self.cursor.x),
                        y: f64::from(self.cursor.y),
                    });
                    out.extend(click(LEFT));
                }
            }
        }
        out
    }

    pub fn cancel(&mut self, id: u64) -> Vec<Action> {
        if self.fingers.remove(&id).is_none() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Some(press) = self.press.take()
            && press.left_down
        {
            out.push(Action::Button {
                button: LEFT,
                down: false,
            });
        }
        if self.fingers.is_empty() {
            self.scroll = None;
        } else if self.mode == Mode::Direct
            && let Some(scroll) = self.scroll.as_mut()
        {
            // The surviving finger must not finish a cancelled two-finger tap.
            scroll.can_tap = false;
        }
        out
    }

    /// Called every frame: a finger that stays put long enough becomes the
    /// long-press gesture. 直接触控 right-clicks there; 触控板 holds the left
    /// button so the next movement drags.
    pub fn tick(&mut self, now: Instant) -> Vec<Action> {
        let Some(press) = self.press.as_mut() else {
            return Vec::new();
        };
        if press.spent || press.dragging || now.duration_since(press.at) < LONG_PRESS {
            return Vec::new();
        }
        press.spent = true;
        let mut out = Vec::new();
        match self.mode {
            Mode::Direct => out.extend(click(RIGHT)),
            Mode::Trackpad => {
                if !press.left_down {
                    press.left_down = true;
                    out.push(Action::Button {
                        button: LEFT,
                        down: true,
                    });
                }
            }
        }
        out
    }

    /// Move the trackpad pointer by `delta` points of picture.
    fn aim(&mut self, delta: Vec2, size: Vec2) {
        if size.x <= 0.0 || size.y <= 0.0 {
            return;
        }
        let step = delta * TRACKPAD_GAIN;
        self.cursor.x = (self.cursor.x + step.x / size.x).clamp(0.0, 1.0);
        self.cursor.y = (self.cursor.y + step.y / size.y).clamp(0.0, 1.0);
    }

    fn middle(&self) -> Option<Pos2> {
        let mut sum = Vec2::ZERO;
        let mut count = 0.0f32;
        for finger in self.fingers.values() {
            sum += finger.last.to_vec2();
            count += 1.0;
        }
        (count > 0.0).then(|| (sum / count).to_pos2())
    }
}

/// A press and release of `button`, as the two messages the host wants.
fn click(button: u32) -> [Action; 2] {
    [
        Action::Button { button, down: true },
        Action::Button {
            button,
            down: false,
        },
    ]
}

/// A picture-local point as the wire's normalized position. Points outside the
/// picture are clamped, so a drag that leaves it keeps pushing against the
/// edge instead of wrapping to the other side.
fn unit(at: Pos2, size: Vec2) -> (f64, f64) {
    if size.x <= 0.0 || size.y <= 0.0 {
        return (0.5, 0.5);
    }
    (
        f64::from((at.x / size.x).clamp(0.0, 1.0)),
        f64::from((at.y / size.y).clamp(0.0, 1.0)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Vec2 = Vec2::new(400.0, 300.0);

    fn at(millis: u64) -> Instant {
        Instant::now() + Duration::from_millis(millis)
    }

    fn point(x: f32, y: f32) -> Pos2 {
        Pos2::new(x, y)
    }

    const LEFT_DOWN: Action = Action::Button {
        button: LEFT,
        down: true,
    };
    const LEFT_UP: Action = Action::Button {
        button: LEFT,
        down: false,
    };
    const RIGHT_CLICK: [Action; 2] = [
        Action::Button {
            button: RIGHT,
            down: true,
        },
        Action::Button {
            button: RIGHT,
            down: false,
        },
    ];

    #[test]
    fn direct_touch_moves_immediately_and_clicks_once_on_lift() {
        let mut g = Gesture::default();
        let pos = point(100.0, 150.0);
        let aim = Action::Move { x: 0.25, y: 0.5 };
        assert_eq!(g.down(1, pos, SIZE, at(0)), [aim]);
        assert_eq!(g.up(1, pos, SIZE, at(80)), [aim, LEFT_DOWN, LEFT_UP]);
        assert!(g.release().is_empty());
    }

    #[test]
    fn direct_touch_drags_with_the_left_button_held() {
        let mut g = Gesture::default();
        let start = point(50.0, 50.0);
        assert!(matches!(
            g.down(1, start, SIZE, at(0)).as_slice(),
            [Action::Move { .. }]
        ));
        // Stay on the original target until the finger crosses the threshold.
        assert!(
            g.moved(1, start + Vec2::new(TAP_SLOP, 0.0), SIZE, at(10))
                .is_empty()
        );
        let out = g.moved(1, point(200.0, 100.0), SIZE, at(30));
        let [LEFT_DOWN, Action::Move { x, y }] = out.as_slice() else {
            panic!("expected a single press before moving, got {out:?}");
        };
        assert!((x - 0.5).abs() < 1e-6 && (y - 1.0 / 3.0).abs() < 1e-6);
        assert!(g.press.as_ref().is_some_and(|press| press.left_down));
        assert!(g.tick(at(500)).is_empty());
        let end = point(300.0, 150.0);
        let aim = Action::Move { x: 0.75, y: 0.5 };
        assert_eq!(g.moved(1, end, SIZE, at(510)), [aim]);
        assert_eq!(g.up(1, end, SIZE, at(520)), [aim, LEFT_UP]);
        assert!(g.release().is_empty());
    }

    #[test]
    fn a_long_press_right_clicks_in_direct_touch() {
        let mut g = Gesture::default();
        let start = at(0);
        let pos = point(100.0, 150.0);
        assert_eq!(
            g.down(1, pos, SIZE, start),
            [Action::Move { x: 0.25, y: 0.5 }]
        );
        assert!(g.tick(start + LONG_PRESS / 2).is_empty());
        assert_eq!(g.tick(start + LONG_PRESS), RIGHT_CLICK);
        assert!(g.tick(at(500)).is_empty());
        assert!(g.up(1, pos, SIZE, at(600)).is_empty());
        assert!(g.tick(at(2000)).is_empty());
    }

    #[test]
    fn moving_after_a_direct_long_press_cannot_start_a_drag() {
        let mut g = Gesture::default();
        g.down(1, point(100.0, 150.0), SIZE, at(0));
        assert_eq!(g.tick(at(500)), RIGHT_CLICK);
        let end = point(200.0, 150.0);
        assert_eq!(
            g.moved(1, end, SIZE, at(550)),
            [Action::Move { x: 0.5, y: 0.5 }]
        );
        assert!(g.up(1, end, SIZE, at(600)).is_empty());
    }

    #[test]
    fn direct_long_press_can_end_before_the_next_tick() {
        let mut g = Gesture::default();
        let start = at(0);
        let pos = point(100.0, 150.0);
        g.down(1, pos, SIZE, start);
        let out = g.up(1, pos, SIZE, start + LONG_PRESS);
        assert_eq!(out[0], Action::Move { x: 0.25, y: 0.5 });
        assert_eq!(&out[1..], RIGHT_CLICK);
        assert!(g.tick(start + LONG_PRESS).is_empty());
    }

    /// 触控板: the finger never clicks on the way down; a tap is a click and a
    /// drag only moves the pointer.
    #[test]
    fn the_trackpad_moves_without_clicking_until_the_finger_lifts() {
        let mut g = Gesture::default();
        g.set_mode(Mode::Trackpad);
        assert!(g.down(1, point(200.0, 150.0), SIZE, at(0)).is_empty());
        let out = g.moved(1, point(260.0, 150.0), SIZE, at(30));
        let Action::Move { x, .. } = out[0] else {
            panic!("a move, got {:?}", out[0]);
        };
        // 60 points of finger, 96 of pointer, on a 400-point-wide picture.
        assert!((x - (0.5 + 96.0 / 400.0)).abs() < 1e-6);
        // A finger that moved the pointer and lifted is not a click: that
        // would put the button down wherever it stopped, every time.
        assert!(g.up(1, point(260.0, 150.0), SIZE, at(60)).is_empty());
    }

    /// A finger that goes down and up without travelling is the click; one
    /// that travels is not, or the button would go down wherever the finger
    /// happened to stop.
    #[test]
    fn a_tap_clicks_on_the_trackpad_and_a_swipe_does_not() {
        let mut tap = Gesture::default();
        tap.set_mode(Mode::Trackpad);
        tap.down(1, point(200.0, 150.0), SIZE, at(0));
        tap.moved(1, point(206.0, 150.0), SIZE, at(10));
        let out = tap.up(1, point(206.0, 150.0), SIZE, at(30));
        let Action::Move { x, y } = out[0] else {
            panic!("a move, got {:?}", out[0]);
        };
        assert_eq!((x, y), (f64::from(tap.cursor().x), 0.5));
        assert_eq!(
            &out[1..],
            [
                Action::Button {
                    button: LEFT,
                    down: true
                },
                Action::Button {
                    button: LEFT,
                    down: false
                },
            ]
        );

        let mut swipe = Gesture::default();
        swipe.set_mode(Mode::Trackpad);
        swipe.down(1, point(200.0, 150.0), SIZE, at(0));
        swipe.moved(1, point(280.0, 150.0), SIZE, at(10));
        assert!(swipe.up(1, point(280.0, 150.0), SIZE, at(30)).is_empty());
    }

    /// 触控板 长按 is press-and-drag: the left button goes down and stays down
    /// until the finger lifts, so a file can be dragged.
    #[test]
    fn a_long_press_holds_the_button_on_the_trackpad() {
        let mut g = Gesture::default();
        g.set_mode(Mode::Trackpad);
        g.down(1, point(100.0, 100.0), SIZE, at(0));
        assert_eq!(
            g.tick(at(LONG_PRESS.as_millis() as u64)),
            vec![Action::Button {
                button: LEFT,
                down: true
            }]
        );
        assert_eq!(g.moved(1, point(140.0, 100.0), SIZE, at(600)).len(), 1);
        assert_eq!(
            g.up(1, point(140.0, 100.0), SIZE, at(700)),
            vec![Action::Button {
                button: LEFT,
                down: false
            }]
        );
    }

    #[test]
    fn a_second_finger_releases_a_confirmed_drag_before_scrolling() {
        let mut g = Gesture::default();
        g.down(1, point(50.0, 150.0), SIZE, at(0));
        assert_eq!(
            g.moved(1, point(100.0, 150.0), SIZE, at(10)),
            [LEFT_DOWN, Action::Move { x: 0.25, y: 0.5 }]
        );
        assert_eq!(g.down(2, point(200.0, 200.0), SIZE, at(20)), [LEFT_UP]);
        assert_eq!(
            g.moved(2, point(200.0, 140.0), SIZE, at(40)),
            [Action::Wheel { dx: 0, dy: -90 }]
        );
        assert!(g.up(1, point(100.0, 150.0), SIZE, at(60)).is_empty());
        assert!(g.up(2, point(200.0, 140.0), SIZE, at(80)).is_empty());
        assert!(g.release().is_empty());
    }

    #[test]
    fn adding_a_second_finger_to_a_drag_cannot_turn_it_into_a_tap() {
        let mut g = Gesture::default();
        let first = point(100.0, 150.0);
        let second = point(200.0, 150.0);
        g.down(1, point(50.0, 150.0), SIZE, at(0));
        g.moved(1, first, SIZE, at(10));
        assert_eq!(g.down(2, second, SIZE, at(20)), [LEFT_UP]);
        assert!(g.up(2, second, SIZE, at(30)).is_empty());
        assert!(g.up(1, first, SIZE, at(40)).is_empty());
    }

    #[test]
    fn two_fingers_scroll_without_pressing_a_button() {
        let mut g = Gesture::default();
        assert!(matches!(
            g.down(1, point(100.0, 100.0), SIZE, at(0)).as_slice(),
            [Action::Move { .. }]
        ));
        assert!(g.down(2, point(200.0, 200.0), SIZE, at(20)).is_empty());
        assert!(g.moved(2, point(200.0, 196.0), SIZE, at(30)).is_empty());
        // One finger of the two moved 60 points, so their middle moved 30: at
        // three wheel units a point that is 90 units, or three quarters of a
        // notch. The host keeps the fraction, so fine scrolling survives.
        let out = g.moved(2, point(200.0, 140.0), SIZE, at(40));
        assert_eq!(
            out,
            vec![Action::Wheel { dx: 0, dy: -90 }],
            "fingers up carry the page up, which is a wheel notch down"
        );
        assert!(g.up(1, point(100.0, 100.0), SIZE, at(60)).is_empty());
        // The last finger lifting ends the scroll; it travelled, so it is not
        // a click.
        assert!(g.up(2, point(200.0, 140.0), SIZE, at(80)).is_empty());
        assert!(g.scroll.is_none());
    }

    /// A two-finger tap that never travelled is a right click.
    #[test]
    fn a_two_finger_tap_right_clicks() {
        let mut g = Gesture::default();
        assert!(matches!(
            g.down(1, point(100.0, 100.0), SIZE, at(0)).as_slice(),
            [Action::Move { .. }]
        ));
        assert!(g.down(2, point(120.0, 100.0), SIZE, at(20)).is_empty());
        assert!(g.moved(1, point(100.0, 103.0), SIZE, at(40)).is_empty());
        assert!(g.up(1, point(100.0, 100.0), SIZE, at(60)).is_empty());
        let out = g.up(2, point(120.0, 100.0), SIZE, at(70));
        let Action::Move { x, y } = out[0] else {
            panic!("a move, got {:?}", out[0]);
        };
        assert!((x - 0.275).abs() < 1e-6 && (y - 1.0 / 3.0).abs() < 1e-6);
        assert_eq!(&out[1..], RIGHT_CLICK);
    }

    /// Switching modes mid-gesture releases what was held: the host must not be
    /// left with a button pressed by a finger that no longer exists.
    #[test]
    fn switching_mode_lets_go_of_everything() {
        let mut g = Gesture::default();
        g.down(1, point(100.0, 100.0), SIZE, at(0));
        g.moved(1, point(150.0, 100.0), SIZE, at(30));
        assert_eq!(g.set_mode(Mode::Trackpad), [LEFT_UP]);
        assert!(!g.active());
        assert!(g.tick(at(5000)).is_empty());
    }

    #[test]
    fn cancelling_or_releasing_a_pending_tap_never_clicks() {
        let mut g = Gesture::default();
        let pos = point(100.0, 150.0);
        for cancel in [true, false] {
            assert_eq!(
                g.down(1, pos, SIZE, at(0)),
                [Action::Move { x: 0.25, y: 0.5 }]
            );
            let out = if cancel { g.cancel(1) } else { g.release() };
            assert!(out.is_empty());
            assert!(!g.active());
            assert!(g.up(1, pos, SIZE, at(30)).is_empty());
            assert!(g.tick(at(500)).is_empty());
        }
    }

    #[test]
    fn cancelling_or_releasing_a_drag_releases_the_button_once() {
        let mut g = Gesture::default();
        for cancel in [true, false] {
            g.down(1, point(100.0, 100.0), SIZE, at(0));
            assert_eq!(
                g.moved(1, point(100.0, 150.0), SIZE, at(10)),
                [LEFT_DOWN, Action::Move { x: 0.25, y: 0.5 }]
            );
            let out = if cancel { g.cancel(1) } else { g.release() };
            assert_eq!(out, [LEFT_UP]);
            assert!(!g.active());
            assert!(g.release().is_empty());
        }
    }

    #[test]
    fn cancelling_one_contact_invalidates_the_two_finger_tap() {
        let mut g = Gesture::default();
        g.down(1, point(100.0, 100.0), SIZE, at(0));
        g.down(2, point(120.0, 100.0), SIZE, at(20));
        assert!(g.cancel(1).is_empty());
        assert!(g.moved(2, point(120.0, 102.0), SIZE, at(40)).is_empty());
        assert!(g.up(2, point(120.0, 100.0), SIZE, at(70)).is_empty());
        assert!(!g.active());
    }

    /// The pointer stays inside the picture: dragging past the edge pushes
    /// against it.
    #[test]
    fn the_trackpad_pointer_stops_at_the_edges() {
        let mut g = Gesture::default();
        g.set_mode(Mode::Trackpad);
        g.down(1, point(200.0, 150.0), SIZE, at(0));
        g.moved(1, point(4000.0, 3000.0), SIZE, at(30));
        assert_eq!(g.cursor(), Pos2::new(1.0, 1.0));
        g.moved(1, point(-4000.0, -3000.0), SIZE, at(60));
        assert_eq!(g.cursor(), Pos2::new(0.0, 0.0));
    }
}
