//! Direct-touch state machine, separate from the software trackpad.
//!
//! Pure `std` + `egui` (only sibling `super::gesture` wire/local types), so both
//! the APK and `tools/ui-preview` compile it without app dependencies.

#![allow(dead_code)]

use super::gesture::{Action, Haptic, LEFT, LocalEvent, RIGHT};
use egui::{Pos2, Vec2, pos2};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub const TAP_SLOP: f32 = 12.0;
pub const LONG_PRESS: Duration = Duration::from_millis(450);
pub const SHORT_PRESS: Duration = Duration::from_millis(180);
pub const WHEEL_UNITS_PER_POINT: f32 = 3.0;

const PAN_START_SLOP: f32 = 10.0;
const DRAG_ARMED_SLOP: f32 = 12.0;
const TWO_LIFT_WINDOW: Duration = Duration::from_millis(180);
const CANCEL_TAP_SPAN: f32 = 8.0;
const PINCH_REL_SLOP: f32 = 0.11;
const PINCH_ABS_SLOP: f32 = 12.0;
const PINCH_RATIO_ABS: f32 = 10.0;
const PINCH_RATIO_REL: f32 = 0.07;
const PINCH_MID_RATIO: f32 = 1.4;
const SCROLL_MID_SLOP: f32 = 12.0;
const SCROLL_MAX_REL: f32 = 0.09;
const SCROLL_TIME_FALLBACK: Duration = Duration::from_millis(160);
const SCROLL_FALLBACK_MID: f32 = 16.0;
const SCROLL_FALLBACK_REL: f32 = 0.13;

/// Explicit single-contact phase for direct touch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    PendingTap,
    LeftDrag,
    LocalPan,
    LongPressPending,
    Consumed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectConfig {
    pub touch_slop: f32,
    pub long_press_ms: u64,
    pub double_tap_ms: u64,
    pub double_tap_slop: f32,
    pub smart_gestures: bool,
    pub two_finger_right: bool,
    pub haptics: bool,
}

impl Default for DirectConfig {
    fn default() -> Self {
        Self {
            touch_slop: TAP_SLOP,
            long_press_ms: LONG_PRESS.as_millis() as u64,
            double_tap_ms: 300,
            double_tap_slop: 48.0,
            smart_gestures: true,
            two_finger_right: true,
            haptics: true,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Press {
    pub(crate) id: u64,
    at: Instant,
    dragging: bool,
    pub(crate) left_down: bool,
    right_fired: bool,
    off_picture: bool,
    panning: bool,
    armed_haptic: bool,
    double_armed: bool,
}

#[derive(Debug, Clone, Copy)]
struct Finger {
    start: Pos2,
    last: Pos2,
    on_picture: bool,
    moved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TwoKind {
    Undecided,
    Pinch,
    Scroll,
    Ending,
}

#[derive(Debug)]
struct TwoFinger {
    ids: (u64, u64),
    start_mid: Pos2,
    last_mid: Pos2,
    start_d: f32,
    prev_d: f32,
    start_at: Instant,
    can_tap: bool,
    kind: TwoKind,
    legacy: bool,
    first_lift: Option<Instant>,
    rest: Vec2,
    aimed: bool,
    pinch_pivot: Pos2,
}

pub struct DirectTouch {
    pub state: State,
    pub(crate) press: Option<Press>,
    pub(crate) two_active: bool,
    fingers: BTreeMap<u64, Finger>,
    two: Option<TwoFinger>,
    local: Vec<LocalEvent>,
    haptics: Vec<Haptic>,
    multi_touched: bool,
    holding: bool,
    zoomed: bool,
    config: DirectConfig,
    last_tap: Option<(Instant, Pos2)>,
    acted: bool,
}

impl Default for DirectTouch {
    fn default() -> Self {
        Self {
            state: State::Idle,
            press: None,
            two_active: false,
            fingers: BTreeMap::new(),
            two: None,
            local: Vec::new(),
            haptics: Vec::new(),
            multi_touched: false,
            holding: true,
            zoomed: false,
            config: DirectConfig::default(),
            last_tap: None,
            acted: false,
        }
    }
}

fn mid_of(a: Pos2, b: Pos2) -> Pos2 {
    pos2((a.x + b.x) * 0.5, (a.y + b.y) * 0.5)
}

fn click(button: u32) -> [Action; 2] {
    [
        Action::Button { button, down: true },
        Action::Button {
            button,
            down: false,
        },
    ]
}

fn unit(at: Pos2, size: Vec2) -> (f64, f64) {
    if size.x <= 0.0 || size.y <= 0.0 {
        return (0.5, 0.5);
    }
    (
        f64::from((at.x / size.x).clamp(0.0, 1.0)),
        f64::from((at.y / size.y).clamp(0.0, 1.0)),
    )
}

fn scroll_wheel(
    rest: &mut Vec2,
    aimed: &mut bool,
    mid: Pos2,
    size: Vec2,
    delta: Vec2,
) -> Vec<Action> {
    *rest += delta * WHEEL_UNITS_PER_POINT;
    let dx = rest.x.trunc();
    let dy = rest.y.trunc();
    if dx == 0.0 && dy == 0.0 {
        return Vec::new();
    }
    rest.x -= dx;
    rest.y -= dy;
    let mut out = Vec::new();
    if !*aimed {
        *aimed = true;
        let (x, y) = unit(mid, size);
        out.push(Action::Move { x, y });
    }
    out.push(Action::Wheel {
        dx: dx as i32,
        dy: dy as i32,
    });
    out
}

impl DirectTouch {
    pub fn holding(&self) -> bool {
        self.holding
    }

    pub fn active(&self) -> bool {
        !self.fingers.is_empty()
    }

    pub fn acted(&self) -> bool {
        self.acted
    }

    pub fn multi_touched(&self) -> bool {
        self.multi_touched
    }

    fn push_local(&mut self, ev: LocalEvent) {
        self.acted = true;
        self.local.push(ev);
    }

    pub fn set_config(&mut self, config: DirectConfig) {
        self.config = DirectConfig {
            touch_slop: if config.touch_slop.is_finite() {
                config.touch_slop.max(1.0)
            } else {
                TAP_SLOP
            },
            ..config
        };
    }

    pub fn set_gesture_options(&mut self, smart: bool, two_right: bool, haptics: bool) {
        self.config.smart_gestures = smart;
        self.config.two_finger_right = two_right;
        self.config.haptics = haptics;
        if !haptics {
            self.haptics.clear();
        }
    }

    #[must_use]
    pub fn set_holding(&mut self, holding: bool) -> Vec<Action> {
        let out = if self.holding && !holding {
            self.release()
        } else {
            Vec::new()
        };
        self.holding = holding;
        out
    }

    pub fn set_zoomed(&mut self, zoomed: bool) {
        self.zoomed = zoomed;
    }

    pub fn take_local(&mut self) -> Vec<LocalEvent> {
        std::mem::take(&mut self.local)
    }

    pub fn take_haptics(&mut self) -> Vec<Haptic> {
        std::mem::take(&mut self.haptics)
    }

    pub fn release(&mut self) -> Vec<Action> {
        self.release_inner()
    }

    fn release_inner(&mut self) -> Vec<Action> {
        let left_down = self.press.as_ref().is_some_and(|p| p.left_down);
        self.fingers.clear();
        self.two = None;
        self.two_active = false;
        self.press = None;
        self.last_tap = None;
        self.multi_touched = false;
        self.acted = false;
        self.state = State::Idle;
        if left_down {
            vec![Action::Button {
                button: LEFT,
                down: false,
            }]
        } else {
            Vec::new()
        }
    }

    pub fn next_repaint_in(&self, now: Instant) -> Option<Duration> {
        if self.two.is_some() || !self.holding {
            return None;
        }
        let press = self.press.as_ref()?;
        if press.right_fired
            || press.dragging
            || press.left_down
            || press.panning
            || press.off_picture
            || !self.fingers.contains_key(&press.id)
        {
            return None;
        }
        let long = Duration::from_millis(self.config.long_press_ms);
        let mut at = press.at + long;
        if self.zoomed && !press.armed_haptic {
            let short = press.at + SHORT_PRESS;
            if short < at {
                at = short;
            }
        }
        Some(at.saturating_duration_since(now))
    }

    fn current_pair_ids(&self) -> Option<(u64, u64)> {
        let mut keys = self.fingers.keys().copied();
        Some((keys.next()?, keys.next()?))
    }

    fn pair_points(&self, ids: (u64, u64)) -> Option<(Pos2, Pos2)> {
        let a = self.fingers.get(&ids.0)?;
        let b = self.fingers.get(&ids.1)?;
        Some((a.last, b.last))
    }

    pub fn down(&mut self, id: u64, at: Pos2, size: Vec2, now: Instant) -> Vec<Action> {
        if self.fingers.is_empty() {
            self.multi_touched = false;
            self.acted = false;
            self.state = State::Idle;
            self.last_tap = self.last_tap.filter(|(t, _)| {
                now.saturating_duration_since(*t)
                    <= Duration::from_millis(self.config.double_tap_ms)
            });
        }
        let on_picture = size.x > 0.0
            && size.y > 0.0
            && at.x >= 0.0
            && at.x < size.x
            && at.y >= 0.0
            && at.y < size.y;
        self.fingers.insert(
            id,
            Finger {
                start: at,
                last: at,
                on_picture,
                moved: false,
            },
        );
        let mut out = Vec::new();
        match self.fingers.len() {
            1 => {
                self.two = None;
                self.two_active = false;
                let mut double_armed = false;
                if self.zoomed && self.holding && on_picture {
                    if let Some((t, pos)) = self.last_tap {
                        double_armed = now.saturating_duration_since(t)
                            <= Duration::from_millis(self.config.double_tap_ms)
                            && pos.distance(at) <= self.config.double_tap_slop;
                    }
                }
                self.last_tap = None;
                if self.holding && on_picture {
                    let (x, y) = unit(at, size);
                    out.push(Action::Move { x, y });
                }
                self.press = Some(Press {
                    id,
                    at: now,
                    dragging: false,
                    left_down: false,
                    right_fired: false,
                    off_picture: !on_picture,
                    panning: false,
                    armed_haptic: false,
                    double_armed,
                });
                self.state = if !on_picture || !self.holding {
                    State::LocalPan
                } else {
                    State::PendingTap
                };
            }
            2 => {
                self.multi_touched = true;
                self.acted = true;
                if self.press.as_ref().is_some_and(|p| p.left_down) {
                    return out;
                }
                let press = self.press.take();
                let can_tap = press.as_ref().is_none_or(|p| {
                    !p.right_fired
                        && !p.panning
                        && !p.off_picture
                        && !self.fingers.get(&p.id).is_some_and(|f| f.moved)
                });
                if let Some(ids) = self.current_pair_ids()
                    && let Some((p1, p2)) = self.pair_points(ids)
                {
                    let m = mid_of(p1, p2);
                    let d = p1.distance(p2).max(1.0);
                    self.two = Some(TwoFinger {
                        ids,
                        start_mid: m,
                        last_mid: m,
                        start_d: d,
                        prev_d: d,
                        start_at: now,
                        can_tap,
                        kind: TwoKind::Undecided,
                        legacy: !self.config.smart_gestures,
                        first_lift: None,
                        rest: Vec2::ZERO,
                        aimed: false,
                        pinch_pivot: m,
                    });
                    self.two_active = true;
                    self.state = State::Idle;
                }
            }
            _ => {
                self.multi_touched = true;
                if let Some(two) = self.two.as_mut() {
                    two.can_tap = false;
                }
            }
        }
        out
    }

    fn advance_long_press(&mut self, now: Instant, out: &mut Vec<Action>) {
        if self.two.is_some() || !self.holding {
            return;
        }
        let long = Duration::from_millis(self.config.long_press_ms);
        if let Some(press) = self.press.as_mut() {
            if press.right_fired
                || press.left_down
                || press.panning
                || press.off_picture
                || !self.fingers.contains_key(&press.id)
            {
                return;
            }
            let elapsed = now.saturating_duration_since(press.at);
            if self.zoomed && !press.armed_haptic && elapsed >= SHORT_PRESS {
                press.armed_haptic = true;
                self.state = State::LongPressPending;
                if self.config.haptics {
                    self.haptics.push(Haptic::Tick);
                }
            } else if elapsed >= SHORT_PRESS {
                self.state = State::LongPressPending;
            }
            if elapsed >= long {
                press.right_fired = true;
                press.armed_haptic = false;
                self.state = State::Consumed;
                out.extend(click(RIGHT));
            }
        }
    }

    pub fn moved(&mut self, id: u64, at: Pos2, size: Vec2, now: Instant) -> Vec<Action> {
        let Some(finger) = self.fingers.get_mut(&id) else {
            return Vec::new();
        };
        let before = finger.last;
        finger.last = at;
        let slop = self.config.touch_slop;
        finger.moved = finger.moved || finger.start.distance(at) > slop;
        let finger_start = finger.start;
        let finger_moved = finger.moved;
        let mut out = Vec::new();
        self.advance_long_press(now, &mut out);

        if self.two.is_some() {
            if !out.is_empty() {
                return out;
            }
            return self.two_moved(id, size, now);
        }

        let Some(press) = self.press.as_mut() else {
            return out;
        };
        if press.id != id {
            return out;
        }
        if press.off_picture {
            let pan_local = !self.holding || self.zoomed;
            if pan_local && (press.panning || finger_start.distance(at) > PAN_START_SLOP) {
                press.panning = true;
                self.state = State::LocalPan;
                self.push_local(LocalEvent::Pan { delta: at - before });
            }
            return out;
        }
        if press.panning {
            self.push_local(LocalEvent::Pan { delta: at - before });
            return out;
        }
        if press.right_fired {
            if self.holding {
                let (x, y) = unit(at, size);
                out.push(Action::Move { x, y });
            }
            return out;
        }
        if press.left_down {
            press.dragging = true;
            self.state = State::LeftDrag;
            let (x, y) = unit(at, size);
            out.push(Action::Move { x, y });
            return out;
        }
        if !self.holding {
            if finger_start.distance(at) > PAN_START_SLOP {
                press.panning = true;
                self.state = State::LocalPan;
                self.push_local(LocalEvent::Pan { delta: at - before });
            }
            return out;
        }
        if self.zoomed {
            if press.double_armed {
                if finger_start.distance(at) > DRAG_ARMED_SLOP {
                    press.left_down = true;
                    press.dragging = true;
                    self.state = State::LeftDrag;
                    let (x, y) = unit(at, size);
                    out.push(Action::Move { x, y });
                    out.push(Action::Button {
                        button: LEFT,
                        down: true,
                    });
                    if self.config.haptics {
                        self.haptics.push(Haptic::Click);
                    }
                }
                return out;
            }
            // Zoomed single finger always pans the local viewport (no timer switch).
            if finger_start.distance(at) > PAN_START_SLOP {
                press.panning = true;
                self.state = State::LocalPan;
                self.push_local(LocalEvent::Pan { delta: at - before });
            }
            return out;
        }
        press.dragging = finger_moved;
        if finger_moved {
            press.left_down = true;
            self.state = State::LeftDrag;
            let (x, y) = unit(at, size);
            out.push(Action::Move { x, y });
            out.push(Action::Button {
                button: LEFT,
                down: true,
            });
        }
        out
    }

    fn two_moved(&mut self, _id: u64, size: Vec2, now: Instant) -> Vec<Action> {
        let out = Vec::new();
        if self.fingers.len() > 2 {
            let pair = self.current_pair_ids().and_then(|i| self.pair_points(i));
            if let Some(two) = self.two.as_mut() {
                two.can_tap = false;
                if let Some((a, b)) = pair {
                    two.last_mid = mid_of(a, b);
                    two.prev_d = a.distance(b).max(1.0);
                }
            }
            return out;
        }
        let ids = self.two.as_ref().map(|t| t.ids).unwrap_or((0, 1));
        if self.fingers.get(&ids.0).is_none() || self.fingers.get(&ids.1).is_none() {
            if let Some(two) = self.two.as_mut() {
                two.kind = TwoKind::Ending;
                two.can_tap = false;
            }
            return out;
        }
        let (p1, p2) = self.pair_points(ids).expect("two finger ids exist");
        let mid = mid_of(p1, p2);
        let d = p1.distance(p2).max(1.0);
        let any_moved = self.fingers.values().any(|f| f.moved);
        let two = self.two.as_mut().expect("checked above");

        if two.legacy {
            two.prev_d = d;
            if !self.holding {
                two.last_mid = mid;
                return out;
            }
            let travel = two.start_mid.distance(mid);
            if travel > self.config.touch_slop || (d - two.start_d).abs() > CANCEL_TAP_SPAN {
                two.can_tap = false;
            }
            if travel <= self.config.touch_slop && two.can_tap {
                two.last_mid = mid;
                return out;
            }
            let delta = mid - two.last_mid;
            two.last_mid = mid;
            return scroll_wheel(&mut two.rest, &mut two.aimed, mid, size, delta);
        }

        match two.kind {
            TwoKind::Ending => {
                if any_moved {
                    two.can_tap = false;
                }
                if two
                    .first_lift
                    .is_some_and(|t| now.saturating_duration_since(t) > TWO_LIFT_WINDOW)
                {
                    two.can_tap = false;
                }
            }
            TwoKind::Pinch => {
                let factor = (d / two.prev_d.max(1.0)).clamp(0.7, 1.4);
                let prev_pivot = two.pinch_pivot;
                two.prev_d = d;
                two.last_mid = mid;
                two.pinch_pivot = mid;
                if (factor - 1.0).abs() > 0.0005 || prev_pivot.distance(mid) > 0.1 {
                    self.push_local(LocalEvent::Pinch {
                        from: prev_pivot,
                        to: mid,
                        factor,
                    });
                }
            }
            TwoKind::Scroll => {
                let delta = mid - two.last_mid;
                two.last_mid = mid;
                two.prev_d = d;
                if self.holding {
                    return scroll_wheel(&mut two.rest, &mut two.aimed, mid, size, delta);
                }
                if delta != Vec2::ZERO {
                    self.push_local(LocalEvent::Pan { delta });
                }
            }
            TwoKind::Undecided => {
                let mid_travel = two.start_mid.distance(mid);
                let abs_span = (d - two.start_d).abs();
                let rel = (d / two.start_d.max(1.0) - 1.0).abs();
                if mid_travel > self.config.touch_slop || abs_span > CANCEL_TAP_SPAN {
                    two.can_tap = false;
                }
                let pinch_rel = rel >= PINCH_REL_SLOP && abs_span >= PINCH_ABS_SLOP;
                let pinch_ratio = abs_span >= PINCH_RATIO_ABS
                    && rel >= PINCH_RATIO_REL
                    && abs_span > PINCH_MID_RATIO * mid_travel.max(1.0);
                if pinch_rel || pinch_ratio {
                    two.kind = TwoKind::Pinch;
                    two.can_tap = false;
                    two.prev_d = d;
                    two.last_mid = mid;
                    two.pinch_pivot = mid;
                    if self.config.haptics {
                        self.haptics.push(Haptic::Tick);
                    }
                    return out;
                }
                let elapsed = now.saturating_duration_since(two.start_at);
                let parallel = mid_travel > SCROLL_MID_SLOP && rel <= SCROLL_MAX_REL;
                let fallback = elapsed >= SCROLL_TIME_FALLBACK
                    && mid_travel > SCROLL_FALLBACK_MID
                    && rel <= SCROLL_FALLBACK_REL;
                if parallel || fallback {
                    two.kind = TwoKind::Scroll;
                    two.can_tap = false;
                    two.rest = Vec2::ZERO;
                    two.prev_d = d;
                    two.last_mid = mid;
                    return out;
                }
                two.prev_d = d;
                two.last_mid = mid;
            }
        }
        out
    }

    pub fn up(&mut self, id: u64, at: Pos2, size: Vec2, now: Instant) -> Vec<Action> {
        let Some(finger) = self.fingers.remove(&id) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if let Some(mut two) = self.two.take() {
            self.press = None;
            self.two_active = false;
            if self.fingers.len() >= 2 {
                if let Some(ids) = self.current_pair_ids()
                    && let Some((p1, p2)) = self.pair_points(ids)
                {
                    let m = mid_of(p1, p2);
                    let d = p1.distance(p2).max(1.0);
                    two.ids = ids;
                    two.start_mid = m;
                    two.last_mid = m;
                    two.pinch_pivot = m;
                    two.start_d = d;
                    two.prev_d = d;
                }
                two.can_tap = false;
                self.two = Some(two);
                self.two_active = true;
                return out;
            }
            let survived_tap = if two.kind == TwoKind::Ending {
                two.can_tap
            } else {
                two.kind == TwoKind::Undecided && two.can_tap
            } && now.saturating_duration_since(two.start_at)
                < Duration::from_millis(self.config.long_press_ms);
            let within_lift = two
                .first_lift
                .is_none_or(|t| now.saturating_duration_since(t) <= TWO_LIFT_WINDOW);
            let tap_ok = survived_tap && within_lift;
            if self.fingers.is_empty() {
                self.state = State::Idle;
                if tap_ok && self.two_finger_right_enabled() && self.holding {
                    let (x, y) = unit(two.start_mid, size);
                    out.push(Action::Move { x, y });
                    out.extend(click(RIGHT));
                    self.acted = true;
                }
                self.last_tap = None;
                return out;
            }
            two.kind = TwoKind::Ending;
            two.can_tap = tap_ok;
            if two.first_lift.is_none() {
                two.first_lift = Some(now);
            }
            self.two = Some(two);
            self.two_active = true;
            return out;
        }

        let Some(press) = self.press.take() else {
            self.state = State::Idle;
            return out;
        };
        if press.id != id {
            self.press = Some(press);
            return out;
        }
        if press.left_down {
            if self.holding && !press.off_picture {
                let (x, y) = unit(at, size);
                out.push(Action::Move { x, y });
            }
            out.push(Action::Button {
                button: LEFT,
                down: false,
            });
            self.state = if self.fingers.is_empty() {
                State::Idle
            } else {
                State::Consumed
            };
            self.last_tap = None;
            return out;
        }
        if press.right_fired {
            // Long-press right click already fired on tick: never add a click here.
            self.state = State::Consumed;
            self.last_tap = None;
            return out;
        }
        if press.panning || press.off_picture || !self.holding {
            self.state = if self.fingers.is_empty() {
                State::Idle
            } else {
                State::Consumed
            };
            self.last_tap = None;
            return out;
        }
        let elapsed = now.saturating_duration_since(press.at);
        let long = Duration::from_millis(self.config.long_press_ms);
        let (x, y) = unit(at, size);
        out.push(Action::Move { x, y });
        if elapsed >= long {
            // Up ran before tick at the timeout: emit right click once and mark consumed.
            out.extend(click(RIGHT));
            self.state = State::Consumed;
            self.last_tap = None;
        } else {
            out.extend(click(LEFT));
            self.state = State::Idle;
            self.last_tap = Some((now, at));
        }
        let _ = finger;
        out
    }

    fn two_finger_right_enabled(&self) -> bool {
        self.config.two_finger_right
    }

    pub fn cancel(&mut self, id: u64) -> Vec<Action> {
        if self.fingers.remove(&id).is_none() {
            return Vec::new();
        }
        self.multi_touched = true;
        self.acted = true;
        self.last_tap = None;
        let mut out = Vec::new();
        let drop_press = self
            .press
            .as_ref()
            .is_some_and(|p| p.id == id || !self.fingers.contains_key(&p.id));
        if drop_press {
            if let Some(press) = self.press.take()
                && press.left_down
            {
                out.push(Action::Button {
                    button: LEFT,
                    down: false,
                });
            }
            self.press = None;
            self.state = State::Consumed;
        } else if let Some(press) = self.press.as_mut()
            && !press.left_down
        {
            press.right_fired = true;
        }
        if let Some(mut two) = self.two.take() {
            two.kind = TwoKind::Ending;
            two.can_tap = false;
            self.two_active = !self.fingers.is_empty();
            if !self.fingers.is_empty() {
                self.two = Some(two);
            }
        }
        if self.fingers.is_empty() {
            self.state = State::Idle;
            self.two_active = false;
        }
        out
    }

    pub fn tick(&mut self, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        self.advance_long_press(now, &mut out);
        out
    }

    pub fn local_contacts_empty(&self) -> bool {
        self.fingers.is_empty() && self.press.is_none() && self.two.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LD: Action = Action::Button {
        button: LEFT,
        down: true,
    };
    const LU: Action = Action::Button {
        button: LEFT,
        down: false,
    };
    const RC: [Action; 2] = [
        Action::Button {
            button: RIGHT,
            down: true,
        },
        Action::Button {
            button: RIGHT,
            down: false,
        },
    ];
    const SIZE: Vec2 = Vec2::new(400.0, 300.0);

    fn at(ms: u64) -> Instant {
        static B: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *B.get_or_init(Instant::now) + Duration::from_millis(ms)
    }

    #[test]
    fn long_press_right_click_exactly_once_across_tick_up_orders() {
        // 1) tick before up
        let mut d = DirectTouch::default();
        d.down(1, pos2(100.0, 100.0), SIZE, at(0));
        assert!(d.tick(at(449)).is_empty());
        assert_eq!(d.tick(at(450)), RC);
        assert!(d.up(1, pos2(100.0, 100.0), SIZE, at(460)).is_empty());
        assert!(d.tick(at(1000)).is_empty());

        // 2) up before tick (past timeout)
        let mut d = DirectTouch::default();
        d.down(1, pos2(100.0, 100.0), SIZE, at(0));
        let aim = Action::Move {
            x: 0.25,
            y: f64::from(100.0_f32 / 300.0),
        };
        assert_eq!(
            d.up(1, pos2(100.0, 100.0), SIZE, at(455)),
            [aim, RC[0], RC[1]].to_vec()
        );
        assert!(d.tick(at(455)).is_empty());
        assert!(d.up(1, pos2(100.0, 100.0), SIZE, at(460)).is_empty());
        assert!(d.tick(at(2000)).is_empty());

        // 3) same-frame up at exact long-press boundary with immediate tick after
        for order_tick_first in [true, false] {
            let mut d = DirectTouch::default();
            d.down(1, pos2(100.0, 100.0), SIZE, at(0));
            let mut total = Vec::new();
            if order_tick_first {
                total.extend(d.tick(at(450)));
                total.extend(d.up(1, pos2(100.0, 100.0), SIZE, at(450)));
            } else {
                total.extend(d.up(1, pos2(100.0, 100.0), SIZE, at(450)));
                total.extend(d.tick(at(450)));
            }
            total.extend(d.tick(at(1000)));
            assert_eq!(
                total.iter().filter(|a| **a == RC[0]).count(),
                1,
                "{total:?}"
            );
            assert!(
                !total.iter().any(|a| *a == LD),
                "long press never presses left"
            );
        }
    }

    #[test]
    fn zoomed_pan_never_sends_remote_move_or_left_button() {
        for hold_ms in [10_u64, 200] {
            let mut d = DirectTouch::default();
            d.set_zoomed(true);
            assert!(matches!(
                d.down(1, pos2(100.0, 100.0), SIZE, at(0)).as_slice(),
                [Action::Move { .. }]
            ));
            assert!(d.moved(1, pos2(105.0, 100.0), SIZE, at(hold_ms)).is_empty());
            let out = d.moved(1, pos2(180.0, 140.0), SIZE, at(hold_ms + 20));
            assert!(
                out.is_empty(),
                "zoomed pan emits zero remote actions: {out:?}"
            );
            assert!(!d.take_local().is_empty(), "local viewport panned");
            assert!(
                d.moved(1, pos2(220.0, 160.0), SIZE, at(hold_ms + 40))
                    .is_empty()
            );
            assert!(!d.take_local().is_empty());
            assert!(
                d.up(1, pos2(220.0, 160.0), SIZE, at(hold_ms + 50))
                    .is_empty()
            );
            assert_eq!(d.state, State::Idle);
            assert!(d.local_contacts_empty());
        }
    }

    #[test]
    fn zoomed_double_tap_hold_drags_remote_without_lock() {
        let mut d = DirectTouch::default();
        d.set_zoomed(true);
        d.set_gesture_options(true, true, false);
        d.down(1, pos2(100.0, 100.0), SIZE, at(0));
        d.up(1, pos2(100.0, 100.0), SIZE, at(60)); // clean tap, records last_tap
        assert!(
            !d.down(1, pos2(102.0, 100.0), SIZE, at(150))
                .iter()
                .any(|a| matches!(a, Action::Button { .. }))
        );
        let out = d.moved(1, pos2(130.0, 120.0), SIZE, at(180));
        assert!(
            out.contains(&LD),
            "double-tap hold starts remote left drag: {out:?}"
        );
        assert!(
            out.iter()
                .any(|a| matches!(a, Action::Move { x, y } if (*x - 0.325).abs() < 1e-5 && (*y - 0.4).abs() < 1e-5)),
            "expected residual move to 0.325/0.4, got {out:?}"
        );
        assert!(d.take_local().is_empty(), "no local pan during remote drag");
        assert!(d.tick(at(2000)).is_empty());
        let up = d.up(1, pos2(130.0, 120.0), SIZE, at(2010));
        assert_eq!(up.last(), Some(&LU));
        assert!(d.local_contacts_empty());
    }

    #[test]
    fn black_band_only_local_pan_and_multi_never_remote() {
        let mut d = DirectTouch::default();
        assert!(d.down(1, pos2(100.0, -20.0), SIZE, at(0)).is_empty());
        assert!(d.moved(1, pos2(100.0, -40.0), SIZE, at(30)).is_empty());
        assert!(d.up(1, pos2(100.0, -40.0), SIZE, at(60)).is_empty());
        assert!(d.tick(at(1000)).is_empty());

        // Black band joins pinch with a finger on the picture: local zoom only.
        d.down(1, pos2(100.0, -20.0), SIZE, at(100));
        d.down(2, pos2(200.0, 100.0), SIZE, at(110));
        d.moved(1, pos2(60.0, -20.0), SIZE, at(130));
        d.moved(2, pos2(240.0, 100.0), SIZE, at(140));
        assert!(
            d.take_local()
                .iter()
                .any(|e| matches!(e, LocalEvent::Pinch { .. }))
        );
        assert!(d.up(1, pos2(60.0, -20.0), SIZE, at(150)).is_empty());
        assert!(d.up(2, pos2(240.0, 100.0), SIZE, at(160)).is_empty());
        assert!(d.local_contacts_empty());
    }

    #[test]
    fn unzoomed_tap_drag_and_two_finger_rules_preserved() {
        let mut d = DirectTouch::default();
        assert_eq!(
            d.down(1, pos2(100.0, 150.0), SIZE, at(0)),
            [Action::Move { x: 0.25, y: 0.5 }]
        );
        assert_eq!(
            d.up(1, pos2(100.0, 150.0), SIZE, at(80)),
            [Action::Move { x: 0.25, y: 0.5 }, LD, LU]
        );
        assert!(d.local_contacts_empty());

        // Two-finger tap: immediate right click at last lift, no delayed second click.
        let mut d = DirectTouch::default();
        d.down(1, pos2(100.0, 150.0), SIZE, at(0));
        d.down(2, pos2(140.0, 150.0), SIZE, at(10));
        assert!(d.up(1, pos2(100.0, 150.0), SIZE, at(40)).is_empty());
        let out = d.up(2, pos2(140.0, 150.0), SIZE, at(50));
        assert_eq!(out.len(), 3, "{out:?}");
        assert!(matches!(out[0], Action::Move { .. }));
        assert_eq!(&out[1..], RC);
        assert!(d.tick(at(1000)).is_empty());
        assert!(d.local_contacts_empty());
    }
}
