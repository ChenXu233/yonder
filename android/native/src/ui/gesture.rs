//! What a finger on the remote picture does to the host's desktop — and to the
//! phone's own view of the picture.
//!
//! Two ways to drive, the way every remote-control client on a phone settles
//! it. **直接触控** puts the host's pointer where the finger lands (and, once the
//! picture is zoomed in, a quick swipe moves the picture rather than dragging
//! an icon). **触控板** leaves the pointer where it was and moves it by the
//! finger's delta.
//!
//! Two-finger gestures separate local magnification from the remote wheel:
//!
//! | gesture | 直接触控 | 触控板 |
//! |---|---|---|
//! | 一指轻点 | 左键单击 | 左键单击 |
//! | 一指直接滑（未放大 / 触控板） | 左键拖动 | 移动光标 |
//! | 放大后一指直接滑（直接触控） | 平移本地画面 | 移动光标（视野跟随） |
//! | 放大后一指短按停一下再滑 | 按住左键拖动 | 移动光标 |
//! | 长按不动 | 右键单击 | 不触发鼠标键（消费轻点资格） |
//! | 双指捏合（智能识别） | 缩放本地画面（可顺带平移） | 以光标为锚缩放本地画面 |
//! | 双指平行滑（智能识别） | 滚轮（落到双指所在窗口） | 滚轮（滚光标所在处） |
//! | 双指双击 | 定点放大 2.5× / 还原全图 | 定点放大 2.5× / 还原全图 |
//! | 双指轻点 | 右键单击（短暂延迟确认非双击） | 右键单击（同样） |
//!
//! Once a two-finger touch is classified as pinch or scroll, that decision is
//! **locked until the fingers lift**: a pinch never emits wheel ticks midway
//! and a scroll never changes the viewport's zoom. Local viewport actions
//! (`LocalEvent`) never leave the phone; only `Action` goes to the host.

use egui::{Pos2, Vec2, pos2};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub const TAP_SLOP: f32 = 12.0;
pub const LONG_PRESS: Duration = Duration::from_millis(450);
pub const SHORT_PRESS: Duration = Duration::from_millis(180);
pub const TWO_TAP_WINDOW: Duration = Duration::from_millis(280);
pub const TRACKPAD_GAIN: f32 = 1.6;
pub const WHEEL_UNITS_PER_POINT: f32 = 3.0;

pub const LEFT: u32 = 1;
pub const RIGHT: u32 = 2;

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
const CANCEL_TAP_SPAN: f32 = 8.0;
const TWO_TAP_MAX_DIST: f32 = 84.0;
const TWO_LIFT_WINDOW: Duration = Duration::from_millis(180);
const DRAG_ARMED_SLOP: f32 = 6.0;
const PAN_START_SLOP: f32 = 10.0;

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
    /// Normalized to the watched screen.
    Move {
        x: f64,
        y: f64,
    },
    Button {
        button: u32,
        down: bool,
    },
    /// Both axes in 1/120 of a notch.
    Wheel {
        dx: i32,
        dy: i32,
    },
}

/// A local viewport change, in picture-local screen points
/// (`screen_pos - full_picture_rect.min`) and screen deltas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LocalEvent {
    Pinch { from: Pos2, to: Pos2, factor: f32 },
    Pan { delta: Vec2 },
    SmartZoom { pivot: Pos2 },
}

/// A light haptic cue on the phone (never sent to the host).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Haptic {
    Tick,
    Click,
}

#[derive(Debug)]
struct Finger {
    start: Pos2,
    last: Pos2,
    on_picture: bool,
    moved: bool,
}

#[derive(Debug)]
struct Press {
    id: u64,
    at: Instant,
    dragging: bool,
    left_down: bool,
    spent: bool,
    off_picture: bool,
    panning: bool,
    armed_haptic: bool,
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

#[derive(Debug, Clone, Copy)]
struct PendingTap {
    deadline: Instant,
    mid_local: Pos2,
    remote: (f64, f64),
}

pub struct Gesture {
    mode: Mode,
    cursor: Pos2,
    fingers: BTreeMap<u64, Finger>,
    press: Option<Press>,
    two: Option<TwoFinger>,
    pending_tap: Option<PendingTap>,
    local: Vec<LocalEvent>,
    haptics: Vec<Haptic>,
    multi_touched: bool,
    holding: bool,
    zoomed: bool,
    smart_gestures: bool,
    two_finger_right: bool,
    haptics_enabled: bool,
    acted: bool,
}

impl Default for Gesture {
    fn default() -> Self {
        Self {
            mode: Mode::Direct,
            cursor: Pos2::new(0.5, 0.5),
            fingers: BTreeMap::new(),
            press: None,
            two: None,
            pending_tap: None,
            local: Vec::new(),
            haptics: Vec::new(),
            multi_touched: false,
            holding: true,
            zoomed: false,
            smart_gestures: true,
            two_finger_right: true,
            haptics_enabled: true,
            acted: false,
        }
    }
}

fn mid_of(a: Pos2, b: Pos2) -> Pos2 {
    pos2((a.x + b.x) * 0.5, (a.y + b.y) * 0.5)
}

fn scroll_wheel(
    rest: &mut Vec2,
    aimed: &mut bool,
    mode: Mode,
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
        if mode == Mode::Direct {
            let (x, y) = unit(mid, size);
            out.push(Action::Move { x, y });
        }
    }
    out.push(Action::Wheel {
        dx: dx as i32,
        dy: dy as i32,
    });
    out
}

impl Gesture {
    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: Mode) -> Vec<Action> {
        if self.mode == mode {
            return Vec::new();
        }
        let out = self.release();
        self.mode = mode;
        out
    }

    pub fn cursor(&self) -> Pos2 {
        self.cursor
    }

    pub fn set_cursor(&mut self, at: Pos2) {
        self.cursor = at;
    }

    pub fn active(&self) -> bool {
        !self.fingers.is_empty()
    }

    pub fn holding(&self) -> bool {
        self.holding
    }

    pub fn multi_touched(&self) -> bool {
        self.multi_touched
    }

    pub fn acted(&self) -> bool {
        self.acted
    }

    fn push_local(&mut self, ev: LocalEvent) {
        self.acted = true;
        self.local.push(ev);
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

    pub fn set_gesture_options(&mut self, smart: bool, two_right: bool, haptics: bool) {
        self.smart_gestures = smart;
        self.two_finger_right = two_right;
        self.haptics_enabled = haptics;
        if !haptics {
            self.haptics.clear();
        }
        if !two_right && !smart {
            self.pending_tap = None;
        }
    }

    pub fn take_local(&mut self) -> Vec<LocalEvent> {
        std::mem::take(&mut self.local)
    }

    pub fn take_haptics(&mut self) -> Vec<Haptic> {
        std::mem::take(&mut self.haptics)
    }

    pub fn next_repaint_in(&self, now: Instant) -> Option<Duration> {
        let mut best: Option<Instant> = None;
        let mut consider = |at: Instant| {
            if best.is_none_or(|b| at < b) {
                best = Some(at);
            }
        };
        if let Some(p) = &self.pending_tap {
            consider(p.deadline);
        }
        if self.two.is_none() && self.holding {
            if let Some(press) = &self.press {
                if !press.spent
                    && !press.dragging
                    && !press.left_down
                    && !press.panning
                    && !press.off_picture
                {
                    consider(press.at + LONG_PRESS);
                    if self.mode == Mode::Direct && self.zoomed && !press.armed_haptic {
                        consider(press.at + SHORT_PRESS);
                    }
                }
            }
        }
        best.map(|at| at.saturating_duration_since(now))
    }

    pub fn release(&mut self) -> Vec<Action> {
        self.fingers.clear();
        self.two = None;
        self.pending_tap = None;
        self.multi_touched = false;
        self.acted = false;
        let mut out = Vec::new();
        if let Some(press) = self.press.take()
            && press.left_down
        {
            out.push(Action::Button {
                button: LEFT,
                down: false,
            });
        }
        out
    }

    #[cfg(test)]
    pub(crate) fn local_contacts_empty(&self) -> bool {
        self.fingers.is_empty()
            && self.press.is_none()
            && self.two.is_none()
            && self.pending_tap.is_none()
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
                if self.mode == Mode::Direct && self.holding && on_picture {
                    let (x, y) = unit(at, size);
                    out.push(Action::Move { x, y });
                }
                self.press = Some(Press {
                    id,
                    at: now,
                    dragging: false,
                    left_down: false,
                    spent: false,
                    off_picture: !on_picture,
                    panning: false,
                    armed_haptic: false,
                });
            }
            2 => {
                self.multi_touched = true;
                self.acted = true;
                if self.press.as_ref().is_some_and(|p| p.left_down) {
                    // Do not drop a remote drag in progress for another finger.
                    return Vec::new();
                }
                let press = self.press.take();
                let can_tap = press.as_ref().is_none_or(|p| {
                    !p.spent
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
                        legacy: !self.smart_gestures,
                        first_lift: None,
                        rest: Vec2::ZERO,
                        aimed: false,
                        pinch_pivot: m,
                    });
                }
                if !can_tap {
                    self.pending_tap = None;
                } else if let Some(p) = self.pending_tap {
                    if now > p.deadline {
                        self.pending_tap = None;
                    }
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

    pub fn moved(&mut self, id: u64, at: Pos2, size: Vec2, now: Instant) -> Vec<Action> {
        let Some(finger) = self.fingers.get_mut(&id) else {
            return Vec::new();
        };
        let before = finger.last;
        finger.last = at;
        finger.moved = finger.moved || finger.start.distance(at) > TAP_SLOP;
        let finger_start = finger.start;
        let finger_moved = finger.moved;
        let mut out = Vec::new();

        if self.two.is_some() {
            if self.fingers.len() > 2 {
                let pair = self.current_pair_ids().and_then(|i| self.pair_points(i));
                if let Some(two) = self.two.as_mut() {
                    two.can_tap = false;
                    if let Some((a, b)) = pair {
                        two.last_mid = mid_of(a, b);
                        two.prev_d = a.distance(b).max(1.0);
                    }
                }
                return Vec::new();
            }
            let ids = self.two.as_ref().map(|t| t.ids).unwrap_or((0, 1));
            if self.fingers.get(&ids.0).is_none() || self.fingers.get(&ids.1).is_none() {
                if let Some(two) = self.two.as_mut() {
                    two.kind = TwoKind::Ending;
                    two.can_tap = false;
                }
                return Vec::new();
            }
            let (p1, p2) = self.pair_points(ids).expect("two finger ids exist");
            let mid = mid_of(p1, p2);
            let d = p1.distance(p2).max(1.0);
            let two = self.two.as_mut().expect("checked above");

            if two.legacy {
                two.prev_d = d;
                if !self.holding {
                    two.last_mid = mid;
                    return out;
                }
                let travel = two.start_mid.distance(mid);
                if travel > TAP_SLOP || (d - two.start_d).abs() > CANCEL_TAP_SPAN {
                    two.can_tap = false;
                }
                if travel <= TAP_SLOP && two.can_tap {
                    two.last_mid = mid;
                    return out;
                }
                let delta = mid - two.last_mid;
                two.last_mid = mid;
                return scroll_wheel(&mut two.rest, &mut two.aimed, self.mode, mid, size, delta);
            }

            match two.kind {
                TwoKind::Ending => {
                    if finger_moved || self.fingers.values().any(|f| f.moved) {
                        two.can_tap = false;
                    }
                    if two
                        .first_lift
                        .is_some_and(|t| now.duration_since(t) > TWO_LIFT_WINDOW)
                    {
                        two.can_tap = false;
                    }
                    return out;
                }
                TwoKind::Pinch => {
                    let factor = (d / two.prev_d.max(1.0)).clamp(0.7, 1.4);
                    let prev_pivot = two.pinch_pivot;
                    two.prev_d = d;
                    two.last_mid = mid;
                    two.pinch_pivot = mid;
                    if self.mode == Mode::Direct {
                        if (factor - 1.0).abs() > 0.0005 || prev_pivot.distance(mid) > 0.1 {
                            self.push_local(LocalEvent::Pinch {
                                from: prev_pivot,
                                to: mid,
                                factor,
                            });
                        }
                    } else {
                        let c = pos2(self.cursor.x * size.x, self.cursor.y * size.y);
                        if (factor - 1.0).abs() > 0.0005 {
                            self.push_local(LocalEvent::Pinch {
                                from: c,
                                to: c,
                                factor,
                            });
                        }
                    }
                    return Vec::new();
                }
                TwoKind::Scroll => {
                    let delta = mid - two.last_mid;
                    two.last_mid = mid;
                    two.prev_d = d;
                    if self.holding {
                        return scroll_wheel(
                            &mut two.rest,
                            &mut two.aimed,
                            self.mode,
                            mid,
                            size,
                            delta,
                        );
                    }
                    if delta != Vec2::ZERO {
                        self.push_local(LocalEvent::Pan { delta });
                    }
                    return Vec::new();
                }
                TwoKind::Undecided => {
                    let mid_travel = two.start_mid.distance(mid);
                    let abs_span = (d - two.start_d).abs();
                    let rel = (d / two.start_d.max(1.0) - 1.0).abs();
                    if mid_travel > TAP_SLOP || abs_span > CANCEL_TAP_SPAN {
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
                        self.pending_tap = None;
                        if self.haptics_enabled {
                            self.haptics.push(Haptic::Tick);
                        }
                        return Vec::new();
                    }
                    let elapsed = now.duration_since(two.start_at);
                    let parallel = if self.holding {
                        mid_travel > SCROLL_MID_SLOP && rel <= SCROLL_MAX_REL
                    } else {
                        mid_travel > SCROLL_MID_SLOP && rel <= 0.10
                    };
                    let fallback = elapsed >= SCROLL_TIME_FALLBACK
                        && mid_travel > SCROLL_FALLBACK_MID
                        && rel <= SCROLL_FALLBACK_REL;
                    if parallel || fallback {
                        two.kind = TwoKind::Scroll;
                        two.can_tap = false;
                        two.rest = Vec2::ZERO;
                        two.prev_d = d;
                        two.last_mid = mid;
                        self.pending_tap = None;
                        return Vec::new();
                    }
                    two.prev_d = d;
                    two.last_mid = mid;
                    return Vec::new();
                }
            }
        }

        let Some(press) = self.press.as_mut() else {
            return Vec::new();
        };
        if press.id != id {
            // A secondary finger that never formed a two-finger gesture never
            // teleports the host's pointer.
            return Vec::new();
        }

        if press.off_picture {
            // A contact that started in the letterbox stays isolated from the
            // host for its whole lifetime, even after sliding onto the picture.
            let pan_local = !self.holding || (self.mode == Mode::Direct && self.zoomed);
            if pan_local && (press.panning || finger_start.distance(at) > PAN_START_SLOP) {
                press.panning = true;
                self.push_local(LocalEvent::Pan { delta: at - before });
            }
            return Vec::new();
        }

        if self.mode == Mode::Trackpad {
            if press.panning || !self.holding {
                if press.panning || finger_start.distance(at) > PAN_START_SLOP {
                    press.panning = true;
                    self.push_local(LocalEvent::Pan { delta: at - before });
                }
                return Vec::new();
            }
            self.aim(at - before, size);
            out.push(Action::Move {
                x: f64::from(self.cursor.x),
                y: f64::from(self.cursor.y),
            });
            return out;
        }

        // Direct touch.
        if press.panning {
            self.push_local(LocalEvent::Pan { delta: at - before });
            return Vec::new();
        }
        if press.spent {
            if self.holding {
                let (x, y) = unit(at, size);
                out.push(Action::Move { x, y });
            }
            return out;
        }
        if press.left_down {
            press.dragging = true;
            let (x, y) = unit(at, size);
            out.push(Action::Move { x, y });
            return out;
        }
        if !self.holding {
            if finger_start.distance(at) > PAN_START_SLOP {
                press.panning = true;
                self.push_local(LocalEvent::Pan { delta: at - before });
            }
            return Vec::new();
        }
        let held = now.duration_since(press.at);
        if self.zoomed {
            // B1: quick swipe on a zoomed picture pans the local view; a press
            // held past SHORT_PRESS before moving drags on the remote.
            if held < SHORT_PRESS && !press.armed_haptic {
                if finger_start.distance(at) > PAN_START_SLOP {
                    press.panning = true;
                    self.push_local(LocalEvent::Pan { delta: at - before });
                }
                return Vec::new();
            }
            if finger_start.distance(at) > DRAG_ARMED_SLOP {
                press.left_down = true;
                press.dragging = true;
                let (x, y) = unit(at, size);
                out.push(Action::Move { x, y });
                out.push(Action::Button {
                    button: LEFT,
                    down: true,
                });
                if self.haptics_enabled {
                    self.haptics.push(Haptic::Click);
                }
            }
            return out;
        }
        // Unzoomed direct touch keeps its original left-button drag.
        press.dragging = finger_moved;
        if finger_moved {
            press.left_down = true;
            let (x, y) = unit(at, size);
            out.push(Action::Move { x, y });
            out.push(Action::Button {
                button: LEFT,
                down: true,
            });
        }
        out
    }

    pub fn up(&mut self, id: u64, at: Pos2, size: Vec2, now: Instant) -> Vec<Action> {
        let Some(finger) = self.fingers.remove(&id) else {
            return Vec::new();
        };
        let _ = at;
        if let Some(mut two) = self.two.take() {
            self.press = None;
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
                return Vec::new();
            }
            let survived_tap = if two.kind == TwoKind::Ending {
                two.can_tap
            } else {
                two.kind == TwoKind::Undecided && two.can_tap
            } && now.duration_since(two.start_at) < LONG_PRESS;
            let within_lift = two
                .first_lift
                .is_none_or(|t| now.duration_since(t) <= TWO_LIFT_WINDOW);
            let tap_ok = survived_tap && within_lift;
            two.kind = TwoKind::Ending;
            two.can_tap = tap_ok;
            if two.first_lift.is_none() {
                two.first_lift = Some(now);
            }
            if self.fingers.is_empty() {
                if tap_ok {
                    return self.finish_two_tap(&two, size, now);
                }
                self.pending_tap = None;
                return Vec::new();
            }
            self.two = Some(two);
            return Vec::new();
        }

        let Some(press) = self.press.take() else {
            return Vec::new();
        };
        if press.id != id {
            self.press = Some(press);
            return Vec::new();
        }
        // A completed contact that never became a two-finger gesture cannot
        // be the second half of a two-finger double tap: drop any pending
        // two-finger right click instead of firing it right after this click.
        self.pending_tap = None;
        // A contact holding the left button owes its release whatever flags
        // were set afterwards; never drop LEFT_UP on an early return.
        let mut release = Vec::new();
        if press.left_down {
            release.push(Action::Button {
                button: LEFT,
                down: false,
            });
        }
        if press.panning || press.off_picture || !self.holding {
            return release;
        }
        let quick = !finger.moved && now.duration_since(press.at) < LONG_PRESS;
        match self.mode {
            Mode::Direct => {
                if press.spent {
                    return release;
                }
                let (x, y) = unit(at, size);
                let mut v = vec![Action::Move { x, y }];
                if press.left_down {
                    v.extend(release);
                } else {
                    v.extend(click(if quick { LEFT } else { RIGHT }));
                }
                v
            }
            Mode::Trackpad => {
                if !press.left_down && quick && !press.spent && !press.off_picture {
                    release.extend(click(LEFT));
                }
                release
            }
        }
    }

    fn finish_two_tap(&mut self, two: &TwoFinger, size: Vec2, now: Instant) -> Vec<Action> {
        if two.legacy {
            self.pending_tap = None;
            if self.two_finger_right && self.holding {
                let (x, y) = self.two_tap_aim(two.start_mid, size);
                let mut v = vec![Action::Move { x, y }];
                v.extend(click(RIGHT));
                return v;
            }
            return Vec::new();
        }
        if let Some(p) = self.pending_tap {
            let second_in_time =
                two.start_at <= p.deadline && now.duration_since(two.start_at) < LONG_PRESS;
            if second_in_time && p.mid_local.distance(two.start_mid) <= TWO_TAP_MAX_DIST {
                self.pending_tap = None;
                self.push_local(LocalEvent::SmartZoom {
                    pivot: two.start_mid,
                });
                if self.haptics_enabled {
                    self.haptics.push(Haptic::Click);
                }
                return Vec::new();
            }
        }
        let remote = self.two_tap_aim(two.start_mid, size);
        self.pending_tap = Some(PendingTap {
            deadline: now + TWO_TAP_WINDOW,
            mid_local: two.start_mid,
            remote,
        });
        Vec::new()
    }

    fn two_tap_aim(&self, mid: Pos2, size: Vec2) -> (f64, f64) {
        match self.mode {
            Mode::Direct => unit(mid, size),
            Mode::Trackpad => (f64::from(self.cursor.x), f64::from(self.cursor.y)),
        }
    }

    pub fn cancel(&mut self, id: u64) -> Vec<Action> {
        if self.fingers.remove(&id).is_none() {
            return Vec::new();
        }
        self.pending_tap = None;
        self.multi_touched = true;
        self.acted = true;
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
        } else if let Some(press) = self.press.as_mut()
            && !press.left_down
        {
            press.spent = true;
        }
        if let Some(mut two) = self.two.take() {
            two.kind = TwoKind::Ending;
            two.can_tap = false;
            if !self.fingers.is_empty() {
                self.two = Some(two);
            }
        }
        out
    }

    pub fn tick(&mut self, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        if let Some(p) = self.pending_tap {
            if let Some(two) = &self.two {
                if two.start_at > p.deadline {
                    self.pending_tap = None;
                }
            } else if self.fingers.is_empty() {
                if now >= p.deadline {
                    self.pending_tap = None;
                    if self.two_finger_right && self.holding {
                        out.push(Action::Move {
                            x: p.remote.0,
                            y: p.remote.1,
                        });
                        out.extend(click(RIGHT));
                    }
                }
            } else if now >= p.deadline || self.fingers.values().any(|f| f.moved) {
                self.pending_tap = None;
            }
        }

        if self.two.is_none() && self.holding {
            if let Some(press) = self.press.as_mut() {
                if press.spent
                    || press.dragging
                    || press.left_down
                    || press.panning
                    || press.off_picture
                    || !self.fingers.contains_key(&press.id)
                {
                    return out;
                }
                let elapsed = now.duration_since(press.at);
                match self.mode {
                    Mode::Trackpad => {
                        if elapsed >= LONG_PRESS {
                            // A physical trackpad has no press-and-hold click:
                            // reaching the long-press timeout only cancels tap.
                            press.spent = true;
                        }
                    }
                    Mode::Direct => {
                        if self.zoomed && !press.armed_haptic && elapsed >= SHORT_PRESS {
                            press.armed_haptic = true;
                            if self.haptics_enabled {
                                self.haptics.push(Haptic::Tick);
                            }
                        }
                        if elapsed >= LONG_PRESS {
                            press.spent = true;
                            press.armed_haptic = false;
                            out.extend(click(RIGHT));
                        }
                    }
                }
            }
        }
        out
    }

    fn aim(&mut self, delta: Vec2, size: Vec2) {
        if size.x <= 0.0 || size.y <= 0.0 {
            return;
        }
        let step = delta * TRACKPAD_GAIN;
        self.cursor.x = (self.cursor.x + step.x / size.x).clamp(0.0, 1.0);
        self.cursor.y = (self.cursor.y + step.y / size.y).clamp(0.0, 1.0);
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;

    const SIZE: Vec2 = Vec2::new(400.0, 300.0);

    fn at(millis: u64) -> Instant {
        static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *BASE.get_or_init(Instant::now) + Duration::from_millis(millis)
    }

    fn point(x: f32, y: f32) -> Pos2 {
        Pos2::new(x, y)
    }

    fn assert_move(a: &Action, x: f64, y: f64) {
        match a {
            Action::Move { x: ax, y: ay } if (ax - x).abs() < 1e-5 && (ay - y).abs() < 1e-5 => {}
            other => panic!("expected Move({x}, {y}), got {other:?}"),
        }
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

    fn two_tap(g: &mut Gesture, t0: u64, c: Pos2) {
        g.down(1, c - vec2(20.0, 0.0), SIZE, at(t0));
        g.down(2, c + vec2(20.0, 0.0), SIZE, at(t0 + 10));
        g.up(1, c - vec2(20.0, 0.0), SIZE, at(t0 + 50));
        g.up(2, c + vec2(20.0, 0.0), SIZE, at(t0 + 60));
    }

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
        assert!(
            g.moved(1, start + Vec2::new(TAP_SLOP, 0.0), SIZE, at(10))
                .is_empty()
        );
        let out = g.moved(1, point(200.0, 100.0), SIZE, at(30));
        let [Action::Move { x, y }, left_down] = out.as_slice() else {
            panic!("expected target move before one press, got {out:?}");
        };
        assert_eq!(*left_down, LEFT_DOWN);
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

    #[test]
    fn the_trackpad_moves_without_clicking_until_the_finger_lifts() {
        let mut g = Gesture::default();
        g.set_mode(Mode::Trackpad);
        assert!(g.down(1, point(200.0, 150.0), SIZE, at(0)).is_empty());
        let out = g.moved(1, point(260.0, 150.0), SIZE, at(30));
        let Action::Move { x, .. } = out[0] else {
            panic!("a move, got {:?}", out[0]);
        };
        assert!((x - (0.5 + 96.0 / 400.0)).abs() < 1e-6);
        assert!(g.up(1, point(260.0, 150.0), SIZE, at(60)).is_empty());
    }

    #[test]
    fn a_tap_clicks_on_the_trackpad_and_a_swipe_does_not() {
        let mut tap = Gesture::default();
        tap.set_mode(Mode::Trackpad);
        tap.down(1, point(200.0, 150.0), SIZE, at(0));
        let small = tap.moved(1, point(206.0, 150.0), SIZE, at(10));
        assert!(small.iter().all(|a| matches!(a, Action::Move { .. })));
        let out = tap.up(1, point(206.0, 150.0), SIZE, at(30));
        assert_eq!(
            out,
            [LEFT_DOWN, LEFT_UP],
            "tap adds no extra Move on release"
        );

        let mut swipe = Gesture::default();
        swipe.set_mode(Mode::Trackpad);
        swipe.down(1, point(200.0, 150.0), SIZE, at(0));
        swipe.moved(1, point(280.0, 150.0), SIZE, at(10));
        assert!(swipe.up(1, point(280.0, 150.0), SIZE, at(30)).is_empty());
    }

    #[test]
    fn a_long_press_on_the_trackpad_never_presses_a_button() {
        let mut g = Gesture::default();
        g.set_mode(Mode::Trackpad);
        assert!(g.down(1, point(100.0, 100.0), SIZE, at(0)).is_empty());
        assert!(g.tick(at(449)).is_empty());
        assert!(g.take_haptics().is_empty());
        assert!(g.tick(at(LONG_PRESS.as_millis() as u64)).is_empty());
        assert!(g.tick(at(900)).is_empty());
        assert!(
            g.take_haptics().is_empty(),
            "no long-press haptic on trackpad"
        );
        let mv = g.moved(1, point(140.0, 100.0), SIZE, at(600));
        assert_eq!(mv.len(), 1);
        assert!(matches!(mv[0], Action::Move { .. }));
        assert_eq!(g.moved(1, point(180.0, 120.0), SIZE, at(650)).len(), 1);
        assert!(
            g.up(1, point(180.0, 120.0), SIZE, at(700)).is_empty(),
            "no click or release owed on lift"
        );
        assert!(g.local_contacts_empty());
        g.down(1, point(180.0, 120.0), SIZE, at(800));
        assert_eq!(
            g.up(1, point(180.0, 120.0), SIZE, at(830)),
            [LEFT_DOWN, LEFT_UP]
        );
    }

    #[test]
    fn a_second_finger_does_not_break_a_confirmed_left_drag() {
        let mut g = Gesture::default();
        g.down(1, point(50.0, 150.0), SIZE, at(0));
        let d = g.moved(1, point(100.0, 150.0), SIZE, at(10));
        assert_eq!(d.len(), 2);
        assert_move(&d[0], 0.25, 0.5);
        assert_eq!(d[1], LEFT_DOWN);
        assert!(g.down(2, point(200.0, 200.0), SIZE, at(20)).is_empty());
        assert!(g.moved(2, point(200.0, 140.0), SIZE, at(40)).is_empty());
        let mv = g.moved(1, point(120.0, 150.0), SIZE, at(45));
        assert_eq!(mv.len(), 1);
        assert_move(&mv[0], 0.3, 0.5);
        let up = g.up(1, point(120.0, 150.0), SIZE, at(60));
        assert_eq!(up.len(), 2);
        assert_move(&up[0], 0.3, 0.5);
        assert_eq!(up[1], LEFT_UP);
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
        assert!(g.down(2, second, SIZE, at(20)).is_empty());
        assert!(g.up(2, second, SIZE, at(30)).is_empty());
        let end = g.up(1, first, SIZE, at(40));
        assert_eq!(end.last(), Some(&LEFT_UP));
        assert!(
            !end.iter()
                .any(|a| matches!(a, Action::Button { button: RIGHT, .. }))
        );
    }

    #[test]
    fn two_parallel_fingers_lock_scroll_and_emit_wheel_without_pressing_buttons() {
        let mut g = Gesture::default();
        assert!(matches!(
            g.down(1, point(100.0, 150.0), SIZE, at(0)).as_slice(),
            [Action::Move { .. }]
        ));
        assert!(g.down(2, point(200.0, 150.0), SIZE, at(20)).is_empty());
        assert!(g.moved(1, point(100.0, 140.0), SIZE, at(25)).is_empty());
        assert!(g.moved(2, point(200.0, 140.0), SIZE, at(26)).is_empty());
        assert!(g.moved(1, point(100.0, 120.0), SIZE, at(30)).is_empty());
        let out = g.moved(2, point(200.0, 120.0), SIZE, at(35));
        assert_eq!(out.len(), 2, "{out:?}");
        assert_move(&out[0], 0.375, 0.4);
        assert_eq!(out[1], Action::Wheel { dx: 0, dy: -30 });
        g.moved(1, point(90.0, 110.0), SIZE, at(45));
        assert!(
            g.take_local().is_empty(),
            "locked scroll never zooms locally"
        );
        g.up(1, point(90.0, 110.0), SIZE, at(60));
        assert!(
            g.moved(2, point(200.0, 130.0), SIZE, at(70)).is_empty(),
            "leftover finger cannot keep scrolling"
        );
        assert!(g.up(2, point(200.0, 130.0), SIZE, at(80)).is_empty());
        assert!(g.two.is_none());
        assert!(g.pending_tap.is_none());
        assert!(g.take_local().is_empty());
    }

    #[test]
    fn a_pinch_locks_out_scroll_and_emits_local_zoom_and_pan_with_haptic() {
        let mut g = Gesture::default();
        g.down(1, point(150.0, 150.0), SIZE, at(0));
        g.down(2, point(250.0, 150.0), SIZE, at(20));
        assert!(g.moved(1, point(145.0, 150.0), SIZE, at(30)).is_empty());
        assert!(g.take_local().is_empty());
        assert!(g.take_haptics().is_empty());
        assert!(g.moved(2, point(262.0, 150.0), SIZE, at(40)).is_empty());
        assert_eq!(g.take_haptics(), vec![Haptic::Tick]);
        assert!(g.take_local().is_empty(), "lock engages without a jump");
        assert!(g.moved(1, point(138.0, 152.0), SIZE, at(50)).is_empty());
        assert!(g.moved(2, point(280.0, 154.0), SIZE, at(60)).is_empty());
        let local = g.take_local();
        assert_eq!(local.len(), 2, "{local:?}");
        let LocalEvent::Pinch {
            from: f1,
            to: t1,
            factor: k1,
        } = local[0]
        else {
            panic!("pinch 1 expected: {:?}", local[0]);
        };
        let LocalEvent::Pinch {
            from: f2,
            to: t2,
            factor: k2,
        } = local[1]
        else {
            panic!("pinch 2 expected: {:?}", local[1]);
        };
        assert!(
            (f1.x - 203.5).abs() < 0.01 && (t1.x - 200.0).abs() < 0.01,
            "{f1:?} -> {t1:?}"
        );
        assert!(
            (t2.x - 209.0).abs() < 0.01 && (t2.y - 153.0).abs() < 0.01,
            "to {t2:?}"
        );
        assert!(
            (f2.x - t1.x).abs() < 1e-4 && (f2.y - t1.y).abs() < 1e-4,
            "chain"
        );
        let d1 = (124.0f32 * 124.0 + 4.0).sqrt();
        let d2 = (142.0f32 * 142.0 + 4.0).sqrt();
        assert!((k1 - d1 / 117.0).abs() < 1e-3, "k1 {k1}");
        assert!((k2 - d2 / d1).abs() < 1e-3, "k2 {k2}");
        g.moved(1, point(138.0, 112.0), SIZE, at(80));
        g.moved(2, point(280.0, 114.0), SIZE, at(85));
        assert!(
            g.take_local()
                .iter()
                .all(|e| matches!(e, LocalEvent::Pinch { .. }))
        );
        g.up(1, point(138.0, 112.0), SIZE, at(90));
        g.up(2, point(280.0, 114.0), SIZE, at(95));
        assert!(g.tick(at(2000)).is_empty());
    }

    #[test]
    fn small_span_jitter_during_parallel_scroll_is_still_scroll() {
        let mut g = Gesture::default();
        g.down(1, point(100.0, 150.0), SIZE, at(0));
        g.down(2, point(300.0, 150.0), SIZE, at(10));
        g.moved(1, point(104.0, 132.0), SIZE, at(20));
        g.moved(2, point(302.0, 114.0), SIZE, at(25));
        g.moved(1, point(106.0, 102.0), SIZE, at(35));
        let out = g.moved(2, point(304.0, 86.0), SIZE, at(40));
        assert!(
            out.iter().any(|a| matches!(a, Action::Wheel { .. })),
            "{out:?}"
        );
        assert!(g.take_local().is_empty());
        assert_eq!(
            g.take_haptics(),
            vec![],
            "scroll does not buzz on every lock"
        );
    }

    #[test]
    fn a_two_finger_tap_right_clicks_after_the_double_tap_window() {
        let mut g = Gesture::default();
        two_tap(&mut g, 0, point(110.0, 100.0));
        assert!(g.tick(at(200)).is_empty());
        let deadline_ms = 60 + TWO_TAP_WINDOW.as_millis() as u64;
        let out = g.tick(at(deadline_ms));
        let Action::Move { x, y } = out[0] else {
            panic!("aim first, got {out:?}");
        };
        assert!(
            (x - 0.275).abs() < 1e-6 && (y - 1.0 / 3.0).abs() < 1e-6,
            "({x}, {y})"
        );
        assert_eq!(&out[1..], RIGHT_CLICK);
        assert!(g.tick(at(deadline_ms + 100)).is_empty());
    }

    #[test]
    fn two_finger_double_tap_emits_smart_zoom_and_never_right_clicks() {
        let mut g = Gesture::default();
        two_tap(&mut g, 0, point(150.0, 150.0));
        assert!(g.take_local().is_empty());
        two_tap(&mut g, 150, point(155.0, 152.0));
        assert_eq!(
            g.take_local(),
            vec![LocalEvent::SmartZoom {
                pivot: point(155.0, 152.0)
            }]
        );
        assert_eq!(g.take_haptics(), vec![Haptic::Click]);
        assert!(g.tick(at(2000)).is_empty());
    }

    #[test]
    fn double_tap_requires_proximity_and_right_click_can_be_disabled() {
        let mut g = Gesture::default();
        two_tap(&mut g, 0, point(60.0, 60.0));
        two_tap(&mut g, 120, point(260.0, 220.0));
        assert!(g.take_local().is_empty());
        assert!(
            !g.tick(at(120 + 60 + TWO_TAP_WINDOW.as_millis() as u64 + 1))
                .is_empty()
        );

        g.set_gesture_options(true, false, true);
        two_tap(&mut g, 1000, point(120.0, 120.0));
        assert!(g.tick(at(1400)).is_empty());
        two_tap(&mut g, 1500, point(120.0, 120.0));
        two_tap(&mut g, 1650, point(120.0, 120.0));
        assert!(matches!(
            g.take_local().as_slice(),
            [LocalEvent::SmartZoom { .. }]
        ));
    }

    #[test]
    fn legacy_mode_scrolls_immediately_and_right_clicks_without_delay() {
        let mut g = Gesture::default();
        g.set_gesture_options(false, true, true);
        g.down(1, point(100.0, 100.0), SIZE, at(0));
        g.down(2, point(200.0, 200.0), SIZE, at(20));
        assert!(g.moved(2, point(200.0, 196.0), SIZE, at(30)).is_empty());
        let out = g.moved(2, point(200.0, 140.0), SIZE, at(40));
        assert!(out.contains(&Action::Wheel { dx: 0, dy: -84 }), "{out:?}");
        assert!(!out.iter().any(|a| matches!(a, Action::Button { .. })));
        assert!(g.take_local().is_empty());

        let mut clean = Gesture::default();
        clean.set_gesture_options(false, true, true);
        clean.down(1, point(100.0, 100.0), SIZE, at(0));
        clean.down(2, point(120.0, 100.0), SIZE, at(10));
        clean.up(1, point(100.0, 100.0), SIZE, at(40));
        let out = clean.up(2, point(120.0, 100.0), SIZE, at(50));
        assert_eq!(&out[out.len() - 2..], &RIGHT_CLICK);
    }

    #[test]
    fn b1_zoomed_direct_swipe_pans_and_short_press_drags() {
        let mut g = Gesture::default();
        g.set_zoomed(true);
        g.down(1, point(100.0, 100.0), SIZE, at(0));
        assert!(g.moved(1, point(103.0, 103.0), SIZE, at(15)).is_empty());
        assert!(g.moved(1, point(115.0, 118.0), SIZE, at(40)).is_empty());
        assert!(!g.take_local().is_empty());
        assert!(g.moved(1, point(130.0, 140.0), SIZE, at(300)).is_empty());
        assert!(!g.take_local().is_empty());
        assert!(g.up(1, point(130.0, 140.0), SIZE, at(320)).is_empty());
        assert!(g.tick(at(2000)).is_empty());

        g.down(1, point(100.0, 100.0), SIZE, at(1000));
        assert!(g.tick(at(1180)).is_empty());
        assert_eq!(g.take_haptics(), vec![Haptic::Tick]);
        let out = g.moved(1, point(120.0, 112.0), SIZE, at(1210));
        assert_eq!(out.len(), 2);
        assert_move(&out[0], 0.3, 112.0 / 300.0);
        assert_eq!(out[1], LEFT_DOWN);
        assert_eq!(g.take_haptics(), vec![Haptic::Click]);
        assert!(g.take_local().is_empty());
        assert!(g.tick(at(1400)).is_empty());
        let up = g.up(1, point(130.0, 115.0), SIZE, at(1250));
        assert_eq!(up.last(), Some(&LEFT_UP));
    }

    #[test]
    fn b1_stationary_long_press_still_right_clicks() {
        let mut g = Gesture::default();
        g.set_zoomed(true);
        g.down(1, point(100.0, 100.0), SIZE, at(0));
        g.tick(at(SHORT_PRESS.as_millis() as u64));
        assert_eq!(g.take_haptics(), vec![Haptic::Tick]);
        assert_eq!(g.tick(at(LONG_PRESS.as_millis() as u64)), RIGHT_CLICK);
        assert!(g.up(1, point(100.0, 100.0), SIZE, at(600)).is_empty());
    }

    #[test]
    fn touching_black_band_outside_zoomed_picture_never_clicks_remote_top_edge() {
        let mut g = Gesture::default();
        g.set_zoomed(true);
        assert!(g.down(1, point(100.0, -40.0), SIZE, at(0)).is_empty());
        assert!(g.up(1, point(100.0, -40.0), SIZE, at(60)).is_empty());
        g.down(1, point(100.0, -30.0), SIZE, at(100));
        g.down(2, point(200.0, 40.0), SIZE, at(120));
        g.moved(1, point(70.0, -35.0), SIZE, at(140));
        g.moved(2, point(240.0, 45.0), SIZE, at(145));
        assert!(!g.take_local().is_empty());
        g.up(1, point(70.0, -35.0), SIZE, at(160));
        g.up(2, point(240.0, 45.0), SIZE, at(170));
        assert!(g.tick(at(5000)).is_empty());
    }

    #[test]
    fn viewing_only_mode_still_pans_and_zooms_locally_without_remote_actions() {
        let mut g = Gesture::default();
        assert!(g.set_holding(false).is_empty());
        assert!(g.down(1, point(100.0, 100.0), SIZE, at(0)).is_empty());
        assert!(g.moved(1, point(150.0, 130.0), SIZE, at(40)).is_empty());
        assert!(!g.take_local().is_empty());
        assert!(g.up(1, point(150.0, 130.0), SIZE, at(60)).is_empty());
        g.down(1, point(120.0, 150.0), SIZE, at(100));
        g.down(2, point(220.0, 150.0), SIZE, at(110));
        g.moved(1, point(95.0, 150.0), SIZE, at(130));
        g.moved(2, point(245.0, 150.0), SIZE, at(135));
        assert!(
            g.take_local()
                .iter()
                .any(|e| matches!(e, LocalEvent::Pinch { .. }))
        );
        g.up(1, point(95.0, 150.0), SIZE, at(150));
        g.up(2, point(245.0, 150.0), SIZE, at(160));
        assert!(g.tick(at(2000)).is_empty());
    }

    #[test]
    fn trackpad_pinch_anchors_on_cursor_and_follows_without_cursor_drift() {
        let mut g = Gesture::default();
        g.set_mode(Mode::Trackpad);
        g.set_cursor(point(0.4, 0.6));
        g.down(1, point(100.0, 100.0), SIZE, at(0));
        g.down(2, point(200.0, 200.0), SIZE, at(20));
        g.moved(1, point(80.0, 100.0), SIZE, at(35));
        g.moved(2, point(230.0, 215.0), SIZE, at(40));
        g.moved(1, point(70.0, 110.0), SIZE, at(55));
        let acts = g.moved(2, point(245.0, 220.0), SIZE, at(60));
        assert!(acts.is_empty());
        let local = g.take_local();
        assert!(!local.is_empty(), "pinch emitted zoom");
        for e in &local {
            let LocalEvent::Pinch { from, to, .. } = e else {
                panic!("pinch only: {e:?}");
            };
            assert_eq!(from, to, "trackpad zoom anchors on cursor");
            assert!(
                (from.x - 160.0).abs() < 1e-3 && (from.y - 180.0).abs() < 1e-3,
                "{from:?}"
            );
        }
        assert_eq!(g.cursor(), point(0.4, 0.6));
    }

    #[test]
    fn next_repaint_in_schedules_pending_tap_and_short_press() {
        let mut g = Gesture::default();
        g.set_zoomed(true);
        let t0 = at(0);
        g.down(1, point(100.0, 100.0), SIZE, t0);
        let in_ms = g
            .next_repaint_in(t0 + Duration::from_millis(20))
            .unwrap()
            .as_millis();
        assert_eq!(in_ms, 160);
        g.release();
        let mut g2 = Gesture::default();
        two_tap(&mut g2, 0, point(120.0, 120.0));
        let now = at(100);
        assert_eq!(
            g2.next_repaint_in(now).unwrap(),
            TWO_TAP_WINDOW - Duration::from_millis(40)
        );
    }

    #[test]
    fn haptics_can_be_switched_off() {
        let mut g = Gesture::default();
        g.set_gesture_options(true, true, false);
        g.down(1, point(150.0, 150.0), SIZE, at(0));
        g.down(2, point(250.0, 150.0), SIZE, at(20));
        g.moved(1, point(120.0, 150.0), SIZE, at(40));
        g.moved(2, point(300.0, 150.0), SIZE, at(45));
        assert!(!g.take_local().is_empty());
        assert!(g.take_haptics().is_empty());
    }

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
            let out = g.moved(1, point(100.0, 150.0), SIZE, at(10));
            assert_eq!(out.len(), 2);
            assert_move(&out[0], 0.25, 0.5);
            assert_eq!(out[1], LEFT_DOWN);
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
        assert!(g.tick(at(5000)).is_empty());
    }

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
    #[test]
    fn interleaved_single_tap_cancels_pending_two_finger_right_click() {
        let mut g = Gesture::default();
        two_tap(&mut g, 0, point(120.0, 120.0));
        // Single-finger tap lands and lifts 60ms later, well before 280ms.
        g.down(7, point(250.0, 200.0), SIZE, at(110));
        let out = g.up(7, point(250.0, 200.0), SIZE, at(130));
        assert!(out.iter().any(|a| matches!(
            a,
            Action::Button {
                button: LEFT,
                down: true
            }
        )));
        assert!(
            g.tick(at(1000)).is_empty(),
            "no late right click after interleaved single tap"
        );
    }

    #[test]
    fn trackpad_first_tap_never_sends_a_move_to_center() {
        let mut g = Gesture::default();
        g.set_mode(Mode::Trackpad);
        for cursor in [point(0.5, 0.5), point(0.2, 0.8)] {
            g.set_cursor(cursor);
            assert!(g.down(1, point(90.0, 70.0), SIZE, at(0)).is_empty());
            assert_eq!(
                g.up(1, point(90.0, 70.0), SIZE, at(40)),
                [LEFT_DOWN, LEFT_UP],
                "cursor {cursor:?} first tap is exactly a left click pair"
            );
            assert_eq!(g.cursor(), cursor);
            assert!(g.local_contacts_empty());
        }
    }

    #[test]
    fn trackpad_long_press_boundaries_and_slide_hold_never_click() {
        for (tick_first, up_ms) in [(true, 450_u64), (true, 500), (false, 450), (false, 500)] {
            let mut g = Gesture::default();
            g.set_mode(Mode::Trackpad);
            assert!(g.down(1, point(100.0, 100.0), SIZE, at(0)).is_empty());
            assert!(g.next_repaint_in(at(10)).is_some());
            if tick_first {
                assert!(g.tick(at(449)).is_empty());
                assert!(g.take_haptics().is_empty());
                assert!(g.tick(at(450)).is_empty());
            }
            let out = g.up(1, point(100.0, 100.0), SIZE, at(up_ms));
            assert!(
                out.is_empty(),
                "tick_first={tick_first} up_ms={up_ms}: {out:?}"
            );
            assert!(g.take_haptics().is_empty());
            assert!(g.tick(at(up_ms + 600)).is_empty());
            assert!(g.local_contacts_empty());
            assert!(
                g.down(1, point(120.0, 110.0), SIZE, at(up_ms + 700))
                    .is_empty()
            );
            assert_eq!(
                g.up(1, point(120.0, 110.0), SIZE, at(up_ms + 730)),
                [LEFT_DOWN, LEFT_UP]
            );
        }

        // Slide away and rest 1-3s before lifting, with or without ticks.
        for (rest_ms, ticks) in [(1000_u64, 0_u32), (2000, 1), (3000, 3)] {
            let mut g = Gesture::default();
            g.set_mode(Mode::Trackpad);
            g.down(1, point(100.0, 100.0), SIZE, at(0));
            let mv = g.moved(1, point(190.0, 140.0), SIZE, at(80));
            assert!(!mv.is_empty() && mv.iter().all(|a| matches!(a, Action::Move { .. })));
            for i in 1..=ticks {
                assert!(g.tick(at(400 + u64::from(i) * 400)).is_empty());
                assert!(g.take_haptics().is_empty());
            }
            assert!(g.up(1, point(190.0, 140.0), SIZE, at(rest_ms)).is_empty());
            assert!(g.take_haptics().is_empty());
            assert!(g.local_contacts_empty());
            g.down(1, point(190.0, 140.0), SIZE, at(rest_ms + 100));
            assert_eq!(
                g.up(1, point(190.0, 140.0), SIZE, at(rest_ms + 130)),
                [LEFT_DOWN, LEFT_UP]
            );
        }
    }

    #[test]
    fn trackpad_moved_first_finger_cancels_two_finger_tap() {
        for smart in [true, false] {
            for second_lifts_first in [false, true] {
                let mut g = Gesture::default();
                g.set_mode(Mode::Trackpad);
                g.set_gesture_options(smart, true, true);
                g.down(1, point(150.0, 150.0), SIZE, at(0));
                let mv = g.moved(1, point(220.0, 150.0), SIZE, at(30));
                assert!(mv.iter().any(|a| matches!(a, Action::Move { .. })));
                g.down(2, point(210.0, 180.0), SIZE, at(50));
                let mut outs = Vec::new();
                if second_lifts_first {
                    outs.push(g.up(2, point(210.0, 180.0), SIZE, at(80)));
                    outs.push(g.up(1, point(220.0, 150.0), SIZE, at(95)));
                } else {
                    outs.push(g.up(1, point(220.0, 150.0), SIZE, at(80)));
                    outs.push(g.up(2, point(210.0, 180.0), SIZE, at(95)));
                }
                outs.push(g.tick(at(95 + TWO_TAP_WINDOW.as_millis() as u64 + 50)));
                assert!(
                    outs.iter()
                        .flatten()
                        .all(|a| !matches!(a, Action::Button { .. })),
                    "smart={smart} second_lifts_first={second_lifts_first}: {outs:?}"
                );
                assert!(g.take_haptics().is_empty());
                assert!(g.local_contacts_empty());
            }
        }

        // Control: an unmoved first finger still allows a two-finger right click.
        for second_lifts_first in [false, true] {
            let mut g = Gesture::default();
            g.set_mode(Mode::Trackpad);
            g.down(1, point(150.0, 150.0), SIZE, at(0));
            g.down(2, point(190.0, 150.0), SIZE, at(10));
            if second_lifts_first {
                assert!(g.up(2, point(190.0, 150.0), SIZE, at(50)).is_empty());
                assert!(g.up(1, point(150.0, 150.0), SIZE, at(60)).is_empty());
            } else {
                assert!(g.up(1, point(150.0, 150.0), SIZE, at(50)).is_empty());
                assert!(g.up(2, point(190.0, 150.0), SIZE, at(60)).is_empty());
            }
            let last_up = at(60);
            assert!(
                g.tick(last_up + TWO_TAP_WINDOW - Duration::from_millis(1))
                    .is_empty()
            );
            let out = g.tick(last_up + TWO_TAP_WINDOW);
            assert_eq!(&out[out.len() - 2..], RIGHT_CLICK, "{out:?}");
        }
    }

    #[test]
    fn black_band_starts_never_move_remote_or_trackpad_cursor() {
        let edges = [
            point(200.0, -20.0),
            point(200.0, SIZE.y + 20.0),
            point(-20.0, 150.0),
            point(SIZE.x + 20.0, 150.0),
        ];
        let inside = point(200.0, 150.0);
        for mode in [Mode::Trackpad, Mode::Direct] {
            for zoomed in [false, true] {
                for edge in edges {
                    let mut g = Gesture::default();
                    g.set_mode(mode);
                    g.set_zoomed(zoomed);
                    g.set_cursor(point(0.3, 0.7));
                    assert!(g.down(1, edge, SIZE, at(0)).is_empty());
                    assert!(g.next_repaint_in(at(10)).is_none());
                    for step in 1..=8u64 {
                        let k = step as f32 / 8.0;
                        let pos = point(
                            edge.x + (inside.x - edge.x) * k,
                            edge.y + (inside.y - edge.y) * k,
                        );
                        let out = g.moved(1, pos, SIZE, at(step * 20));
                        assert!(
                            out.is_empty(),
                            "{mode:?} zoomed={zoomed} edge={edge:?}: {out:?}"
                        );
                    }
                    g.take_local();
                    assert!(g.tick(at(600)).is_empty());
                    assert!(g.tick(at(900)).is_empty());
                    assert!(g.take_haptics().is_empty());
                    assert!(g.up(1, inside, SIZE, at(950)).is_empty());
                    assert!(g.local_contacts_empty());
                    if mode == Mode::Trackpad {
                        assert_eq!(g.cursor(), point(0.3, 0.7), "trackpad cursor unchanged");
                    }
                }
            }
        }
    }

    #[test]
    fn secondary_cancel_does_not_poison_direct_left_drag() {
        let mut g = Gesture::default();
        assert_eq!(
            g.down(1, point(50.0, 150.0), SIZE, at(0)),
            [Action::Move { x: 0.125, y: 0.5 }]
        );
        let down = g.moved(1, point(100.0, 150.0), SIZE, at(10));
        assert_move(&down[0], 0.25, 0.5);
        assert_eq!(down[1], LEFT_DOWN);
        assert!(g.down(2, point(200.0, 150.0), SIZE, at(20)).is_empty());
        assert!(
            g.cancel(2).is_empty(),
            "secondary cancel emits nothing for the main drag"
        );
        let mv = g.moved(1, point(140.0, 150.0), SIZE, at(40));
        assert_eq!(mv.len(), 1);
        assert_move(&mv[0], 0.35, 0.5);
        let up = g.up(1, point(140.0, 150.0), SIZE, at(60));
        assert_eq!(up.len(), 2, "{up:?}");
        assert_move(&up[0], 0.35, 0.5);
        assert_eq!(up[1], LEFT_UP);
        assert!(g.local_contacts_empty());
        assert!(g.release().is_empty());
    }

    #[test]
    fn release_clears_every_contact_buffer_and_is_idempotent() {
        let mut g = Gesture::default();
        two_tap(&mut g, 0, point(120.0, 120.0));
        assert!(g.pending_tap.is_some());
        assert!(g.release().is_empty());
        assert!(g.local_contacts_empty());
        assert!(g.tick(at(10_000)).is_empty());

        let mut g = Gesture::default();
        g.down(1, point(100.0, 100.0), SIZE, at(0));
        g.down(2, point(200.0, 100.0), SIZE, at(10));
        assert!(g.two.is_some());
        assert!(g.release().is_empty());
        assert!(g.local_contacts_empty());
        assert!(g.up(1, point(100.0, 100.0), SIZE, at(50)).is_empty());
        assert!(g.up(2, point(200.0, 100.0), SIZE, at(60)).is_empty());
        assert!(g.release().is_empty());

        let mut g = Gesture::default();
        g.down(1, point(100.0, 100.0), SIZE, at(0));
        g.moved(1, point(150.0, 120.0), SIZE, at(20));
        assert_eq!(g.set_holding(false), [LEFT_UP]);
        assert!(g.local_contacts_empty());
        assert!(g.set_holding(false).is_empty());
        assert!(g.set_holding(true).is_empty());
        assert!(g.set_holding(false).is_empty());
    }
}
