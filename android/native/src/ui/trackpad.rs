//! Software trackpad gesture state machine, fed by raw hardware-timestamped
//! touches from `android_input`. Separate from `direct_touch`.
//!
//! Pure `std` + `egui` (only sibling `super::gesture` wire/local types): touch
//! thresholds, timeouts, sensitivity and scroll direction arrive via structs,
//! so both the APK and `tools/ui-preview` compile this file without JNI/prefs.

#![allow(dead_code)]

use super::gesture::{Action, Haptic, LEFT, LocalEvent, RIGHT, WHEEL_UNITS_PER_POINT};
use egui::{Pos2, Rect, Vec2, pos2};
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

pub const TRACKPAD_GAIN: f32 = 1.6;
pub const RING_FADE_NS: u64 = 180_000_000;
pub const RAW_QUEUE_CAP: usize = 2048;
const MIN_DOUBLE_TAP_MS_DEFAULT: u64 = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccelCurve {
    Linear = 0,
    Standard = 1,
    High = 2,
}

impl AccelCurve {
    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn of(code: u8) -> Self {
        match code {
            0 => Self::Linear,
            2 => Self::High,
            _ => Self::Standard,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => crate::i18n::settings::settings_t(crate::i18n::lang()).curve_linear,
            Self::Standard => {
                crate::i18n::settings::settings_t(crate::i18n::lang()).filter_standard
            }
            Self::High => crate::i18n::settings::settings_t(crate::i18n::lang()).curve_high,
        }
    }
}

pub fn accel_factor(speed_px_per_ms: f32, curve: AccelCurve) -> f32 {
    if !speed_px_per_ms.is_finite() || speed_px_per_ms <= 0.0 {
        return 1.0;
    }
    match curve {
        AccelCurve::Linear => 1.0,
        AccelCurve::Standard => {
            if speed_px_per_ms <= 0.5 {
                1.0
            } else {
                (1.0 + (speed_px_per_ms - 0.5) / 1.5 * 0.5).min(1.5)
            }
        }
        AccelCurve::High => {
            if speed_px_per_ms <= 0.4 {
                1.0
            } else {
                (1.0 + (speed_px_per_ms - 0.4) / 1.2).min(2.0)
            }
        }
    }
}

pub fn clean_sensitivity(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.5, 3.0)
    } else {
        1.0
    }
}

/// System `ViewConfiguration` parameters. Slop values are physical window px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchParams {
    pub touch_slop_px: f32,
    pub double_tap_slop_px: f32,
    pub double_tap_timeout_ms: u64,
    pub long_press_timeout_ms: u64,
    pub min_double_tap_interval_ms: u64,
}

impl Default for TouchParams {
    fn default() -> Self {
        Self {
            touch_slop_px: 24.0,
            double_tap_slop_px: 48.0,
            double_tap_timeout_ms: 300,
            long_press_timeout_ms: 500,
            min_double_tap_interval_ms: MIN_DOUBLE_TAP_MS_DEFAULT,
        }
    }
}

impl TouchParams {
    pub fn sane(self) -> Self {
        let slop = if self.touch_slop_px.is_finite() && self.touch_slop_px >= 1.0 {
            self.touch_slop_px
        } else {
            24.0
        };
        let dslop = if self.double_tap_slop_px.is_finite() && self.double_tap_slop_px >= 1.0 {
            self.double_tap_slop_px
        } else {
            2.0 * slop
        };
        Self {
            touch_slop_px: slop,
            double_tap_slop_px: dslop,
            double_tap_timeout_ms: if self.double_tap_timeout_ms > 0 {
                self.double_tap_timeout_ms
            } else {
                300
            },
            long_press_timeout_ms: if self.long_press_timeout_ms > 0 {
                self.long_press_timeout_ms
            } else {
                500
            },
            min_double_tap_interval_ms: self.min_double_tap_interval_ms,
        }
    }

    fn slop2(&self) -> f32 {
        self.touch_slop_px * self.touch_slop_px
    }

    fn lns(&self) -> u64 {
        self.long_press_timeout_ms.saturating_mul(1_000_000)
    }

    fn dtime_ns(&self) -> u64 {
        self.double_tap_timeout_ms.saturating_mul(1_000_000)
    }

    fn mint_ns(&self) -> u64 {
        self.min_double_tap_interval_ms.saturating_mul(1_000_000)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackpadConfig {
    pub sensitivity: f32,
    pub accel: AccelCurve,
    pub natural_scroll: bool,
    pub two_finger_right: bool,
    pub haptics: bool,
}

impl Default for TrackpadConfig {
    fn default() -> Self {
        Self {
            sensitivity: 1.0,
            accel: AccelCurve::Standard,
            natural_scroll: false,
            two_finger_right: true,
            haptics: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RawKind {
    Down,
    Move,
    Up,
    Cancel,
    /// Palm, stylus takeover or full-device cancel: cancel all active touches.
    CancelAll,
}

/// One raw finger contact sample. `px` is physical window pixels; `time_ns` is
/// `MotionEvent.eventTime()` (ms) converted to nanoseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawTouch {
    pub id: u64,
    pub kind: RawKind,
    pub px: Pos2,
    pub time_ns: i64,
}

#[derive(Default, Debug)]
pub struct RawQueue {
    events: VecDeque<RawTouch>,
    pub overflowed: bool,
}

impl RawQueue {
    pub fn push(&mut self, ev: RawTouch) {
        if self.overflowed {
            return;
        }
        if self.events.len() >= RAW_QUEUE_CAP {
            self.events.clear();
            self.overflowed = true;
            return;
        }
        self.events.push_back(ev);
    }

    pub fn extend<I: IntoIterator<Item = RawTouch>>(&mut self, iter: I) {
        for ev in iter {
            self.push(ev);
        }
    }

    pub fn take_events(&mut self) -> (Vec<RawTouch>, bool) {
        let events = self.events.drain(..).collect();
        let overflowed = std::mem::take(&mut self.overflowed);
        (events, overflowed)
    }

    pub fn clear(&mut self) {
        self.events.clear();
        self.overflowed = false;
    }
}

#[derive(Debug, Default)]
pub struct RawBatch {
    pub events: Vec<RawTouch>,
    pub overflowed: bool,
    pub params: Option<TouchParams>,
}

/// Screen geometry for hit testing: rectangles are egui points, raw touches
/// arrive in physical px and are divided by `ppp` before hit testing.
pub struct Geom {
    pub area: Rect,
    pub picture: Rect,
    pub ui_rects: Vec<Rect>,
    pub ppp: f32,
}

impl Geom {
    fn canvas_member(&self, px: Pos2, ppp: f32) -> bool {
        let p = pos2(px.x / ppp, px.y / ppp);
        self.area.contains(p) && !self.ui_rects.iter().any(|r| r.contains(p))
    }

    fn on_picture(&self, px: Pos2, ppp: f32) -> bool {
        let p = pos2(px.x / ppp, px.y / ppp);
        self.picture.contains(p)
    }
}

/// The six explicit trackpad states; `off_picture` lives on `Finger`.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    TapPending { id: u64, deadline_ns: Option<u64> },
    MoveOnly { id: u64 },
    SecondTapHold { id: u64 },
    Dragging { id: u64 },
    LongPressConsumed { id: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LastTap {
    pub up_t_ns: u64,
    pub up_px: Pos2,
}

#[derive(Clone, Copy, Debug)]
struct Finger {
    order: u64,
    start_px: Pos2,
    last_px: Pos2,
    sent_px: Pos2,
    max_dev_sq: f32,
    down_t_ns: u64,
    last_move_t_ns: u64,
    canvas_member: bool,
    on_picture: bool,
    off_picture: bool,
}

impl Finger {
    fn ok(&self) -> bool {
        self.canvas_member && self.on_picture
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MultiKind {
    Undecided,
    Scroll,
    Pinch,
}

#[derive(Debug)]
struct MultiTrack {
    kind: MultiKind,
    ids: (u64, u64),
    seg_a: Pos2,
    seg_b: Pos2,
    axis: Vec2,
    last_mid: Pos2,
    prev_d: f32,
    wheel_rest: Vec2,
    two_tap_ok: bool,
    aborted: bool,
    lifted: bool,
    pair_t_ns: u64,
}

#[derive(Debug)]
struct Ring {
    id: Option<u64>,
    pos: Pos2,
    fade_start_ns: Option<u64>,
    fade_end_ns: Option<u64>,
}

pub struct Trackpad {
    pub state: State,
    params: TouchParams,
    config: TrackpadConfig,
    holding: bool,
    ppp: f32,
    cursor: Pos2,
    pub last_tap: Option<LastTap>,
    contacts: BTreeMap<u64, Finger>,
    next_order: u64,
    multi: Option<MultiTrack>,
    single_suppressed: bool,
    episode_cancelled: bool,
    episode_peak_raw: usize,
    three_tap_ok: bool,
    three_tap_geom: bool,
    episode_start_t_ns: u64,
    left_held: bool,
    pressed_mods: Vec<u32>,
    latched: Vec<u32>,
    origin_ns: Option<i64>,
    last_t_ns: u64,
    anchor: (u64, Instant),
    display_ns: u64,
    picture_size_pts: Vec2,
    local: Vec<LocalEvent>,
    haptics: Vec<Haptic>,
    rings: Vec<Ring>,
    acted: bool,
    multi_touched: bool,
    latch_consumed: bool,
}

impl Default for Trackpad {
    fn default() -> Self {
        Self::with_params(TouchParams::default())
    }
}

impl Trackpad {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_params(params: TouchParams) -> Self {
        Self {
            state: State::Idle,
            params: params.sane(),
            config: TrackpadConfig::default(),
            holding: true,
            ppp: 1.0,
            cursor: pos2(0.5, 0.5),
            last_tap: None,
            contacts: BTreeMap::new(),
            next_order: 0,
            multi: None,
            single_suppressed: false,
            episode_cancelled: false,
            episode_peak_raw: 0,
            three_tap_ok: true,
            three_tap_geom: true,
            episode_start_t_ns: 0,
            left_held: false,
            pressed_mods: Vec::new(),
            latched: Vec::new(),
            origin_ns: None,
            last_t_ns: 0,
            anchor: (0, Instant::now()),
            display_ns: 0,
            picture_size_pts: Vec2::new(1920.0, 1080.0),
            local: Vec::new(),
            haptics: Vec::new(),
            rings: Vec::new(),
            acted: false,
            multi_touched: false,
            latch_consumed: false,
        }
    }

    pub fn set_touch_params(&mut self, params: TouchParams) {
        self.params = params.sane();
    }

    pub fn touch_params(&self) -> TouchParams {
        self.params
    }

    pub fn set_config(&mut self, mut config: TrackpadConfig) {
        config.sensitivity = clean_sensitivity(config.sensitivity);
        self.config = config;
        if !config.haptics {
            self.haptics.clear();
        }
    }

    pub fn set_latched(&mut self, usages: &[u32]) {
        self.latched = usages.to_vec();
    }

    pub fn cursor(&self) -> Pos2 {
        self.cursor
    }

    pub fn set_cursor(&mut self, at: Pos2) {
        if at.x.is_finite() && at.y.is_finite() {
            self.cursor = pos2(at.x.clamp(0.0, 1.0), at.y.clamp(0.0, 1.0));
        }
    }

    pub fn active(&self) -> bool {
        !self.contacts.is_empty() || self.left_held
    }

    pub fn acted(&self) -> bool {
        self.acted
    }

    pub fn multi_touched(&self) -> bool {
        self.multi_touched
    }

    pub fn take_local(&mut self) -> Vec<LocalEvent> {
        std::mem::take(&mut self.local)
    }

    pub fn take_haptics(&mut self) -> Vec<Haptic> {
        std::mem::take(&mut self.haptics)
    }

    pub fn take_latch_consumed(&mut self) -> bool {
        std::mem::take(&mut self.latch_consumed)
    }

    pub fn left_held(&self) -> bool {
        self.left_held
    }

    pub fn local_contacts_empty(&self) -> bool {
        self.contacts.is_empty()
            && self.multi.is_none()
            && !self.left_held
            && self.pressed_mods.is_empty()
            && !self.single_suppressed
            && matches!(self.state, State::Idle)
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

    pub fn release(&mut self) -> Vec<Action> {
        let mut out = Vec::new();
        self.release_press(&mut out);
        self.contacts.clear();
        self.multi = None;
        self.last_tap = None;
        self.single_suppressed = false;
        self.episode_cancelled = false;
        self.episode_peak_raw = 0;
        self.three_tap_ok = true;
        self.three_tap_geom = true;
        self.state = State::Idle;
        self.acted = false;
        self.multi_touched = false;
        self.rings.clear();
        self.latch_consumed = false;
        out
    }

    pub fn rings(&self) -> Vec<(Pos2, f32)> {
        self.rings
            .iter()
            .map(|r| {
                let alpha = match (r.fade_start_ns, r.fade_end_ns) {
                    (Some(start), Some(end)) if end > start => {
                        let now = self.display_ns.clamp(start, end);
                        0.38 * (end - now) as f32 / (end - start) as f32
                    }
                    (Some(_), Some(_)) => 0.0,
                    _ => 0.38,
                };
                (r.pos, alpha)
            })
            .collect()
    }

    pub fn next_repaint_in(&self, frame_now: Instant) -> Option<Duration> {
        let now_rel = self.frame_now_rel(frame_now);
        let mut best_ns: Option<u64> = None;
        let mut consider = |at: u64| {
            if at > now_rel {
                let left = at - now_rel;
                if best_ns.is_none_or(|b| left < b) {
                    best_ns = Some(left);
                }
            }
        };
        if let State::TapPending {
            deadline_ns: Some(d),
            ..
        } = self.state
        {
            consider(d);
        }
        for r in &self.rings {
            if let Some(end) = r.fade_end_ns {
                consider(end);
            }
        }
        best_ns.map(Duration::from_nanos)
    }

    fn frame_now_rel(&self, frame_now: Instant) -> u64 {
        let elapsed = frame_now
            .saturating_duration_since(self.anchor.1)
            .as_nanos()
            .min(u64::MAX as u128) as u64;
        self.anchor.0.saturating_add(elapsed)
    }

    /// Event-time timer advance (called with hardware timestamps only).
    fn advance_to(&mut self, t: u64) {
        if let State::TapPending {
            id,
            deadline_ns: Some(d),
        } = self.state
            && d <= t
        {
            self.state = State::LongPressConsumed { id };
        }
        self.advance_rings(t);
    }

    fn advance_rings(&mut self, t: u64) {
        self.display_ns = self.display_ns.max(t);
        self.rings
            .retain(|r| !r.fade_end_ns.is_some_and(|end| end <= t));
    }

    fn fade_ring(&mut self, id: u64, t: u64) {
        for ring in &mut self.rings {
            if ring.id == Some(id) {
                ring.id = None;
                ring.fade_start_ns = Some(t);
                ring.fade_end_ns = Some(t.saturating_add(RING_FADE_NS));
            }
        }
    }

    pub fn feed(&mut self, events: &[RawTouch], frame_now: Instant, geom: &Geom) -> Vec<Action> {
        let ppp = if geom.ppp.is_finite() && geom.ppp > 0.0 {
            geom.ppp
        } else {
            1.0
        };
        self.ppp = ppp;
        self.picture_size_pts = geom.picture.size();
        let mut out = Vec::new();
        for ev in events {
            let origin = *self.origin_ns.get_or_insert(ev.time_ns);
            let rel = ev.time_ns.saturating_sub(origin).max(0) as u64;
            let t = rel.max(self.last_t_ns);
            self.last_t_ns = t;
            self.anchor = (t, frame_now);
            self.advance_to(t);
            match ev.kind {
                RawKind::Down => self.on_down(*ev, t, geom, &mut out),
                RawKind::Move => self.on_move(*ev, t, geom, &mut out),
                RawKind::Up => self.on_up(*ev, t, geom, &mut out),
                RawKind::Cancel => self.on_cancel(ev.id, t, &mut out),
                RawKind::CancelAll => self.on_cancel_all(t, &mut out),
            }
            self.display_ns = self.display_ns.max(t);
        }
        let now_rel = self.frame_now_rel(frame_now);
        self.advance_rings(now_rel);
        out
    }

    pub fn tick(&mut self, frame_now: Instant) -> Vec<Action> {
        // Frame ticks never consume tap eligibility (only hardware timestamps do),
        // so inserted stall frames can never change remote output sequences.
        let now_rel = self.frame_now_rel(frame_now);
        self.advance_rings(now_rel);
        Vec::new()
    }
}

fn dist_sq(a: Pos2, b: Pos2) -> f32 {
    let d = a - b;
    d.x * d.x + d.y * d.y
}

fn mid_px(a: Pos2, b: Pos2) -> Pos2 {
    pos2((a.x + b.x) * 0.5, (a.y + b.y) * 0.5)
}

impl Trackpad {
    fn release_press(&mut self, out: &mut Vec<Action>) {
        if self.left_held {
            out.push(Action::Button {
                button: LEFT,
                down: false,
            });
            self.left_held = false;
        }
        let mods = std::mem::take(&mut self.pressed_mods);
        for usage in mods.into_iter().rev() {
            out.push(Action::Key { usage, down: false });
        }
    }

    fn wrap_click(&mut self, button: u32, out: &mut Vec<Action>) {
        let mods = std::mem::take(&mut self.latched);
        for &usage in &mods {
            out.push(Action::Key { usage, down: true });
        }
        out.push(Action::Button { button, down: true });
        out.push(Action::Button {
            button,
            down: false,
        });
        for &usage in mods.iter().rev() {
            out.push(Action::Key { usage, down: false });
        }
        if !mods.is_empty() {
            self.latch_consumed = true;
        }
    }

    fn aim_move(&mut self, delta_px: Vec2, dt_ns: u64, geom: &Geom, out: &mut Vec<Action>) {
        let size_px = geom.picture.size() * self.ppp;
        if size_px.x <= 1e-3 || size_px.y <= 1e-3 {
            return;
        }
        let dt_ms = (dt_ns.max(1_000_000) as f32) / 1_000_000.0;
        let speed = (delta_px.x * delta_px.x + delta_px.y * delta_px.y).sqrt() / dt_ms.max(1.0);
        let gain = TRACKPAD_GAIN
            * clean_sensitivity(self.config.sensitivity)
            * accel_factor(speed, self.config.accel);
        self.cursor.x = (self.cursor.x + delta_px.x / size_px.x * gain).clamp(0.0, 1.0);
        self.cursor.y = (self.cursor.y + delta_px.y / size_px.y * gain).clamp(0.0, 1.0);
        out.push(Action::Move {
            x: f64::from(self.cursor.x),
            y: f64::from(self.cursor.y),
        });
    }

    fn first_contact_id(&self) -> u64 {
        self.contacts
            .iter()
            .min_by_key(|(_, f)| f.order)
            .map(|(id, _)| *id)
            .unwrap_or(0)
    }

    fn ensure_multi(&mut self, t: u64, prev_tp_id: Option<u64>) {
        if self.multi.is_some() {
            return;
        }
        let mut cms: Vec<(u64, u64)> = self
            .contacts
            .iter()
            .filter(|(_, f)| f.canvas_member)
            .map(|(id, f)| (*id, f.order))
            .collect();
        cms.sort_by_key(|(_, order)| *order);
        let Some((a_id, b_id)) = (cms.first().zip(cms.get(1))).map(|(a, b)| (a.0, b.0)) else {
            return;
        };
        let Some(fa) = self.contacts.get(&a_id).copied() else {
            return;
        };
        let Some(fb) = self.contacts.get(&b_id).copied() else {
            return;
        };
        let seg_a = fa.last_px;
        let seg_b = fb.last_px;
        let sep0 = seg_a - seg_b;
        let axis = if sep0.x * sep0.x + sep0.y * sep0.y > 1e-4 {
            sep0 / (sep0.x * sep0.x + sep0.y * sep0.y).sqrt()
        } else {
            egui::vec2(1.0, 0.0)
        };
        let two_tap_ok = self.contacts.len() == 2
            && self.episode_peak_raw == 2
            && fa.on_picture
            && fb.on_picture
            && prev_tp_id == Some(a_id)
            && fa.max_dev_sq <= self.params.slop2();
        let pair_t_ns = fa.down_t_ns.max(fb.down_t_ns);
        self.multi = Some(MultiTrack {
            kind: MultiKind::Undecided,
            ids: (a_id, b_id),
            seg_a,
            seg_b,
            axis,
            last_mid: mid_px(seg_a, seg_b),
            prev_d: (dist_sq(seg_a, seg_b)).sqrt().max(1.0),
            wheel_rest: Vec2::ZERO,
            two_tap_ok,
            aborted: false,
            lifted: false,
            pair_t_ns,
        });
        let _ = t;
    }

    fn on_down(&mut self, ev: RawTouch, t: u64, geom: &Geom, out: &mut Vec<Action>) {
        if self.contacts.is_empty() {
            self.multi_touched = false;
            self.acted = false;
            self.single_suppressed = false;
            self.episode_cancelled = false;
            self.episode_peak_raw = 0;
            self.three_tap_ok = true;
            self.three_tap_geom = true;
            self.next_order = 0;
            self.episode_start_t_ns = t;
            self.state = State::Idle;
        }
        let prev_tp_id = match self.state {
            State::TapPending { id, .. } if !self.episode_cancelled && !self.single_suppressed => {
                Some(id)
            }
            _ => None,
        };
        let cm = geom.canvas_member(ev.px, self.ppp);
        let op = geom.on_picture(ev.px, self.ppp);
        let order = self.next_order;
        self.next_order += 1;
        self.contacts.insert(
            ev.id,
            Finger {
                order,
                start_px: ev.px,
                last_px: ev.px,
                sent_px: ev.px,
                max_dev_sq: 0.0,
                down_t_ns: t,
                last_move_t_ns: t,
                canvas_member: cm,
                on_picture: op,
                off_picture: !op,
            },
        );
        let pos_pt = pos2(ev.px.x / self.ppp, ev.px.y / self.ppp);
        self.rings.push(Ring {
            id: Some(ev.id),
            pos: pos_pt,
            fade_start_ns: None,
            fade_end_ns: None,
        });
        self.episode_peak_raw = self.episode_peak_raw.max(self.contacts.len());
        self.three_tap_geom &= cm && op;

        if self.contacts.len() >= 2 {
            self.multi_touched = true;
            self.acted = true;
            self.last_tap = None;
            self.release_press(out);
            if let Some(m) = self.multi.as_mut() {
                if self.contacts.len() != 2 {
                    m.two_tap_ok = false;
                    m.aborted = true;
                }
            }
            let primary = self.first_contact_id();
            self.state = State::LongPressConsumed { id: primary };
            self.single_suppressed = true;
            self.ensure_multi(t, prev_tp_id);
            return;
        }

        let slop_d = self.params.double_tap_slop_px;
        let is_second = self.holding
            && cm
            && op
            && self.last_tap.is_some_and(|lt| {
                let dt = t.saturating_sub(lt.up_t_ns);
                dt >= self.params.mint_ns()
                    && dt <= self.params.dtime_ns()
                    && dist_sq(ev.px, lt.up_px) <= slop_d * slop_d
            });
        self.last_tap = None;
        if is_second {
            let mods = std::mem::take(&mut self.latched);
            for &usage in &mods {
                out.push(Action::Key { usage, down: true });
            }
            out.push(Action::Button {
                button: LEFT,
                down: true,
            });
            self.left_held = true;
            if !mods.is_empty() {
                self.latch_consumed = true;
            }
            self.pressed_mods = mods;
            self.state = State::SecondTapHold { id: ev.id };
            self.acted = true;
        } else if cm && op {
            self.state = State::TapPending {
                id: ev.id,
                deadline_ns: Some(t.saturating_add(self.params.lns())),
            };
        } else {
            self.state = State::LongPressConsumed { id: ev.id };
        }
    }

    fn on_move(&mut self, ev: RawTouch, t: u64, geom: &Geom, out: &mut Vec<Action>) {
        let prev_px = {
            let Some(f) = self.contacts.get_mut(&ev.id) else {
                return;
            };
            let prev = f.last_px;
            f.last_px = ev.px;
            let d = ev.px - f.start_px;
            f.max_dev_sq = f.max_dev_sq.max(d.x * d.x + d.y * d.y);
            prev
        };
        let pos_pt = pos2(ev.px.x / self.ppp, ev.px.y / self.ppp);
        for ring in &mut self.rings {
            if ring.id == Some(ev.id) {
                ring.pos = pos_pt;
            }
        }
        let slop2 = self.params.slop2();
        let moved_beyond_slop = self
            .contacts
            .get(&ev.id)
            .is_some_and(|f| f.max_dev_sq > slop2);
        if moved_beyond_slop {
            self.three_tap_ok = false;
        }

        if self.contacts.len() >= 2 || self.multi.is_some() {
            self.single_suppressed = true;
            self.multi_touched = true;
            self.acted = true;
            if self.multi.is_none() {
                self.ensure_multi(t, None);
            }
            self.step_multi(out);
            return;
        }

        match self.state.clone() {
            State::TapPending { id, .. } if id == ev.id => {
                if t.saturating_sub(self.contact_down_t(ev.id)) >= self.params.lns() {
                    self.state = State::LongPressConsumed { id: ev.id };
                    self.single_move_step(ev.id, ev.px, prev_px, t, geom, out);
                } else if moved_beyond_slop {
                    self.state = State::MoveOnly { id: ev.id };
                    if self.holding {
                        if let Some(f) = self.contacts.get(&ev.id).copied()
                            && f.ok()
                        {
                            self.aim_move(
                                ev.px - f.start_px,
                                t.saturating_sub(f.down_t_ns),
                                geom,
                                out,
                            );
                            self.mark_sent(ev.id, ev.px, t);
                        }
                    }
                }
            }
            State::MoveOnly { id } | State::LongPressConsumed { id } if id == ev.id => {
                self.single_move_step(ev.id, ev.px, prev_px, t, geom, out);
            }
            State::SecondTapHold { id } if id == ev.id => {
                let d2 = self
                    .contacts
                    .get(&ev.id)
                    .map(|f| dist_sq(ev.px, f.start_px))
                    .unwrap_or(0.0);
                if d2 > slop2 {
                    self.state = State::Dragging { id: ev.id };
                    if self.holding
                        && let Some(f) = self.contacts.get(&ev.id).copied()
                    {
                        self.aim_move(ev.px - f.start_px, t.saturating_sub(f.down_t_ns), geom, out);
                        self.mark_sent(ev.id, ev.px, t);
                    }
                }
            }
            State::Dragging { id } if id == ev.id => {
                if self.holding
                    && let Some(f) = self.contacts.get(&ev.id).copied()
                {
                    self.aim_move(
                        ev.px - f.sent_px,
                        t.saturating_sub(f.last_move_t_ns),
                        geom,
                        out,
                    );
                    self.mark_sent(ev.id, ev.px, t);
                }
            }
            _ => {}
        }
    }

    fn contact_down_t(&self, id: u64) -> u64 {
        self.contacts.get(&id).map(|f| f.down_t_ns).unwrap_or(0)
    }

    fn mark_sent(&mut self, id: u64, px: Pos2, t: u64) {
        if let Some(f) = self.contacts.get_mut(&id) {
            f.sent_px = px;
            f.last_move_t_ns = t;
        }
    }

    fn single_move_step(
        &mut self,
        id: u64,
        px: Pos2,
        prev_px: Pos2,
        t: u64,
        geom: &Geom,
        out: &mut Vec<Action>,
    ) {
        let Some(f) = self.contacts.get(&id).copied() else {
            return;
        };
        if self.holding && f.ok() {
            let delta = px - f.sent_px;
            if delta.x != 0.0 || delta.y != 0.0 {
                self.aim_move(delta, t.saturating_sub(f.last_move_t_ns), geom, out);
                self.mark_sent(id, px, t);
            }
        } else if !self.holding && f.canvas_member {
            let d = px - prev_px;
            if d.x != 0.0 || d.y != 0.0 {
                self.local.push(LocalEvent::Pan {
                    delta: d / self.ppp,
                });
                self.acted = true;
            }
        }
    }
}
impl Trackpad {
    fn step_multi(&mut self, out: &mut Vec<Action>) {
        enum Step {
            None,
            Wheel(i32, i32),
            Pan(Vec2),
            Pinch(f32),
        }
        let step = {
            let holding = self.holding;
            let ns = self.config.natural_scroll;
            let slop = self.params.touch_slop_px;
            let slop2 = self.params.slop2();
            let ppp = self.ppp;
            let Some(m) = self.multi.as_mut() else {
                return;
            };
            if m.aborted || m.lifted {
                return;
            }
            let (Some(a), Some(b)) = (
                self.contacts.get(&m.ids.0).copied(),
                self.contacts.get(&m.ids.1).copied(),
            ) else {
                m.aborted = true;
                m.two_tap_ok = false;
                return;
            };
            if self.contacts.values().any(|f| f.max_dev_sq > slop2) {
                m.two_tap_ok = false;
            }
            let mid = mid_px(a.last_px, b.last_px);
            if m.kind == MultiKind::Undecided {
                let d1 = a.last_px - m.seg_a;
                let d2 = b.last_px - m.seg_b;
                let sep = (d1.x - d2.x) * m.axis.x + (d1.y - d2.y) * m.axis.y;
                let mx = (d1.x + d2.x) * 0.5;
                let my = (d1.y + d2.y) * 0.5;
                let mid_travel = (mx * mx + my * my).sqrt();
                let pinch = sep.abs() >= 2.0 * slop && sep.abs() > mid_travel;
                let scroll = mid_travel > slop
                    && (d1.x * d2.x + d1.y * d2.y) > 0.0
                    && sep.abs() < mid_travel;
                if pinch || scroll {
                    m.kind = if pinch {
                        MultiKind::Pinch
                    } else {
                        MultiKind::Scroll
                    };
                    m.two_tap_ok = false;
                    m.last_mid = mid;
                    m.prev_d = dist_sq(a.last_px, b.last_px).sqrt().max(1.0);
                    m.wheel_rest = Vec2::ZERO;
                    if pinch && self.config.haptics {
                        self.haptics.push(Haptic::Tick);
                    }
                }
                return;
            }
            match m.kind {
                MultiKind::Scroll => {
                    let delta_px = mid - m.last_mid;
                    m.last_mid = mid;
                    let delta_pts = delta_px / ppp;
                    if delta_px.x == 0.0 && delta_px.y == 0.0 {
                        Step::None
                    } else if holding {
                        let s = if ns { 1.0 } else { -1.0 };
                        m.wheel_rest += delta_pts * (s * WHEEL_UNITS_PER_POINT);
                        let dx = m.wheel_rest.x.trunc();
                        let dy = m.wheel_rest.y.trunc();
                        m.wheel_rest.x -= dx;
                        m.wheel_rest.y -= dy;
                        if dx == 0.0 && dy == 0.0 {
                            Step::None
                        } else {
                            Step::Wheel(dx as i32, dy as i32)
                        }
                    } else {
                        Step::Pan(delta_pts)
                    }
                }
                MultiKind::Pinch => {
                    let d = dist_sq(a.last_px, b.last_px).sqrt().max(1.0);
                    let factor = (d / m.prev_d.max(1.0)).clamp(0.7, 1.4);
                    m.prev_d = d;
                    m.last_mid = mid;
                    if (factor - 1.0).abs() > 0.0005 {
                        Step::Pinch(factor)
                    } else {
                        Step::None
                    }
                }
                MultiKind::Undecided => Step::None,
            }
        };
        match step {
            Step::None => {}
            Step::Wheel(dx, dy) => out.push(Action::Wheel { dx, dy }),
            Step::Pan(delta) => {
                self.local.push(LocalEvent::Pan { delta });
                self.acted = true;
            }
            Step::Pinch(factor) => {
                let c = pos2(
                    self.cursor.x * self.picture_size_pts.x,
                    self.cursor.y * self.picture_size_pts.y,
                );
                self.local.push(LocalEvent::Pinch {
                    from: c,
                    to: c,
                    factor,
                });
                self.acted = true;
            }
        }
    }

    fn on_up(&mut self, ev: RawTouch, t: u64, geom: &Geom, out: &mut Vec<Action>) {
        if !self.contacts.contains_key(&ev.id) {
            return;
        }
        self.fade_ring(ev.id, t);
        if let Some(f) = self.contacts.get_mut(&ev.id) {
            f.last_px = ev.px;
            let d = ev.px - f.start_px;
            f.max_dev_sq = f.max_dev_sq.max(d.x * d.x + d.y * d.y);
        }
        let slop2 = self.params.slop2();

        if self.multi.is_some() || self.contacts.len() >= 2 || self.single_suppressed {
            if self
                .contacts
                .get(&ev.id)
                .is_some_and(|f| f.max_dev_sq > slop2)
            {
                self.three_tap_ok = false;
                if let Some(m) = self.multi.as_mut() {
                    m.two_tap_ok = false;
                }
            }
            self.contacts.remove(&ev.id);
            if let Some(m) = self.multi.as_mut() {
                if t.saturating_sub(m.pair_t_ns) >= self.params.lns() {
                    m.two_tap_ok = false;
                }
            }
            if !self.contacts.is_empty() {
                if let Some(m) = self.multi.as_mut() {
                    m.lifted = true;
                }
                let primary = self.first_contact_id();
                self.state = State::LongPressConsumed { id: primary };
                self.single_suppressed = true;
                return;
            }
            let lns = self.params.lns();
            let three_ok = !self.episode_cancelled
                && self.episode_peak_raw == 3
                && self.three_tap_ok
                && self.three_tap_geom
                && t.saturating_sub(self.episode_start_t_ns) < lns;
            let right_ok = !three_ok
                && !self.episode_cancelled
                && self.holding
                && self.config.two_finger_right
                && self
                    .multi
                    .as_ref()
                    .is_some_and(|m| m.two_tap_ok && m.kind == MultiKind::Undecided && !m.aborted);
            self.reset_episode_after_lift(out);
            if three_ok {
                self.local.push(LocalEvent::ToggleKeyboard);
                self.acted = true;
            } else if right_ok {
                self.wrap_click(RIGHT, out);
                self.acted = true;
            }
            return;
        }

        let Some(f) = self.contacts.remove(&ev.id) else {
            return;
        };
        match self.state.clone() {
            State::TapPending { id, .. } if id == ev.id => {
                let ok = !self.episode_cancelled
                    && f.ok()
                    && !f.off_picture
                    && f.max_dev_sq <= slop2
                    && self.holding
                    && t.saturating_sub(f.down_t_ns) < self.params.lns();
                if ok {
                    self.wrap_click(LEFT, out);
                    self.last_tap = Some(LastTap {
                        up_t_ns: t,
                        up_px: ev.px,
                    });
                    self.acted = true;
                } else {
                    self.last_tap = None;
                }
                self.state = State::Idle;
            }
            State::MoveOnly { id } | State::LongPressConsumed { id } if id == ev.id => {
                if self.holding && f.ok() {
                    let residual = ev.px - f.sent_px;
                    if residual.x != 0.0 || residual.y != 0.0 {
                        self.aim_move(residual, t.saturating_sub(f.last_move_t_ns), geom, out);
                    }
                }
                self.last_tap = None;
                self.state = State::Idle;
            }
            State::SecondTapHold { id } | State::Dragging { id } if id == ev.id => {
                if matches!(self.state, State::Dragging { .. }) && self.holding {
                    let residual = ev.px - f.sent_px;
                    if residual.x != 0.0 || residual.y != 0.0 {
                        self.aim_move(residual, t.saturating_sub(f.last_move_t_ns), geom, out);
                    }
                }
                self.release_press(out);
                self.last_tap = None;
                self.state = State::Idle;
                self.acted = true;
            }
            _ => {
                self.release_press(out);
                self.last_tap = None;
                self.state = State::Idle;
            }
        }
    }

    fn reset_episode_after_lift(&mut self, out: &mut Vec<Action>) {
        self.release_press(out);
        self.multi = None;
        self.last_tap = None;
        self.single_suppressed = false;
        self.episode_cancelled = false;
        self.episode_peak_raw = 0;
        self.three_tap_ok = true;
        self.three_tap_geom = true;
        self.state = State::Idle;
    }

    fn on_cancel(&mut self, id: u64, t: u64, out: &mut Vec<Action>) {
        if !self.contacts.contains_key(&id) {
            return;
        }
        self.fade_ring(id, t);
        self.contacts.remove(&id);
        self.episode_cancelled = true;
        self.three_tap_ok = false;
        self.last_tap = None;
        self.multi_touched = true;
        self.acted = true;
        if let Some(m) = self.multi.as_mut() {
            m.two_tap_ok = false;
            m.aborted = true;
        }
        self.release_press(out);
        if self.contacts.is_empty() {
            self.single_suppressed = false;
            self.state = State::Idle;
        } else {
            let primary = self.first_contact_id();
            self.single_suppressed = true;
            self.state = State::LongPressConsumed { id: primary };
        }
    }

    fn on_cancel_all(&mut self, t: u64, out: &mut Vec<Action>) {
        let _ = t;
        self.release_press(out);
        self.contacts.clear();
        self.multi = None;
        self.rings.clear();
        self.last_tap = None;
        self.single_suppressed = false;
        self.episode_cancelled = false;
        self.episode_peak_raw = 0;
        self.three_tap_ok = true;
        self.three_tap_geom = true;
        self.state = State::Idle;
        self.acted = false;
        self.multi_touched = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    const LEFT_CLICK: [Action; 2] = [LEFT_DOWN, LEFT_UP];

    fn base() -> Instant {
        static B: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *B.get_or_init(Instant::now)
    }

    fn params() -> TouchParams {
        TouchParams {
            touch_slop_px: 20.0,
            double_tap_slop_px: 40.0,
            double_tap_timeout_ms: 300,
            long_press_timeout_ms: 500,
            min_double_tap_interval_ms: 40,
        }
    }

    fn tp() -> Trackpad {
        let mut t = Trackpad::with_params(params());
        t.set_config(TrackpadConfig {
            sensitivity: 1.0,
            accel: AccelCurve::Linear,
            natural_scroll: false,
            two_finger_right: true,
            haptics: true,
        });
        t
    }

    fn geom() -> Geom {
        Geom {
            area: Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0)),
            picture: Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0)),
            ui_rects: vec![Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 20.0))],
            ppp: 1.0,
        }
    }

    fn band_geom() -> Geom {
        Geom {
            area: Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0)),
            picture: Rect::from_min_max(pos2(0.0, 50.0), pos2(400.0, 250.0)),
            ui_rects: vec![],
            ppp: 1.0,
        }
    }

    fn e(id: u64, kind: RawKind, x: f32, y: f32, ms: i64) -> RawTouch {
        RawTouch {
            id,
            kind,
            px: pos2(x, y),
            time_ns: ms * 1_000_000,
        }
    }

    fn step(t: &mut Trackpad, evs: Vec<RawTouch>, ms: i64) -> Vec<Action> {
        t.feed(
            &evs,
            base() + Duration::from_millis(ms.max(0) as u64),
            &geom(),
        )
    }

    fn tap(t: &mut Trackpad, id: u64, x: f32, y: f32, t0: i64) -> Vec<Action> {
        let mut out = step(t, vec![e(id, RawKind::Down, x, y, t0)], t0);
        out.extend(step(t, vec![e(id, RawKind::Up, x, y, t0 + 40)], t0 + 40));
        out
    }

    fn count_btn(out: &[Action], button: u32, down: bool) -> usize {
        out.iter()
            .filter(|a| matches!(a, Action::Button { button: b, down: d } if *b == button && *d == down))
            .count()
    }

    #[test]
    fn tap_lifts_immediately_without_move_or_double_wait() {
        for cursor in [pos2(0.5, 0.5), pos2(0.23, 0.61)] {
            let mut t = tp();
            t.set_cursor(cursor);
            let out = tap(&mut t, 1, 200.0, 150.0, 0);
            assert_eq!(out, LEFT_CLICK, "tap emits one pair immediately, no Move");
            assert_eq!(t.cursor(), cursor);
            assert!(t.local_contacts_empty());
            assert!(step(&mut t, vec![], 1000).is_empty(), "no delayed output");
            assert!(t.tick(base() + Duration::from_secs(5)).is_empty());
        }
    }

    #[test]
    fn slop_circle_jitter_moves_zero_and_clicks_once() {
        let mut t = tp();
        step(&mut t, vec![e(1, RawKind::Down, 200.0, 150.0, 0)], 0);
        // Circle of radius exactly slop: d2 == S2 stays inside slop.
        for i in 0..8 {
            let ang = i as f32 * std::f32::consts::PI / 4.0;
            let x = 200.0 + 20.0 * ang.cos();
            let y = 150.0 + 20.0 * ang.sin();
            assert!(
                step(
                    &mut t,
                    vec![e(1, RawKind::Move, x, y, i as i64 * 5 + 1)],
                    10
                )
                .is_empty()
            );
        }
        assert_eq!(
            step(&mut t, vec![e(1, RawKind::Up, 200.0, 150.0, 60)], 60),
            LEFT_CLICK
        );

        // Cross slop: first MoveOnly move compensates residual from start (fresh, outside double window).
        step(&mut t, vec![e(2, RawKind::Down, 200.0, 150.0, 500)], 500);
        assert!(step(&mut t, vec![e(2, RawKind::Move, 220.0, 150.0, 510)], 510).is_empty());
        let out = step(&mut t, vec![e(2, RawKind::Move, 221.0, 150.0, 520)], 520);
        assert_eq!(out.len(), 1, "residual move only");
        // 21px * 1.6 gain / 400px width = 0.084.
        let expected_x = 0.5 + 21.0 * 1.6 / 400.0;
        assert!(
            matches!(out[0], Action::Move { x, .. } if (x - expected_x).abs() < 1e-5),
            "{out:?}"
        );
        let back = step(&mut t, vec![e(2, RawKind::Move, 200.0, 150.0, 530)], 530);
        assert!(!back.is_empty() && back.iter().all(|a| matches!(a, Action::Move { .. })));
        assert_eq!(
            t.state,
            State::MoveOnly { id: 2 },
            "sliding back never re-arms tap"
        );
        assert!(step(&mut t, vec![e(2, RawKind::Up, 200.0, 150.0, 540)], 540).is_empty());
    }

    #[test]
    fn move_only_rest_long_never_clicks() {
        for rest in [1000_i64, 2000, 3000] {
            for ticks in [false, true] {
                let mut t = tp();
                step(&mut t, vec![e(1, RawKind::Down, 100.0, 100.0, 0)], 0);
                assert!(!step(&mut t, vec![e(1, RawKind::Move, 160.0, 120.0, 50)], 50).is_empty());
                if ticks {
                    for k in 1..=5 {
                        assert!(step(&mut t, vec![], k * 400).is_empty());
                        assert!(
                            t.tick(base() + Duration::from_millis((k * 400) as u64))
                                .is_empty()
                        );
                    }
                }
                assert!(step(&mut t, vec![e(1, RawKind::Up, 160.0, 120.0, rest)], rest).is_empty());
                assert!(t.local_contacts_empty());
            }
        }
    }

    #[test]
    fn long_press_boundaries_448_455_never_lose_or_duplicate() {
        let mut p = params();
        p.long_press_timeout_ms = 450;
        for l_ms in [450_u64, 500] {
            let mut p = p.clone();
            p.long_press_timeout_ms = l_ms;
            for up_ms in [l_ms - 2, l_ms, l_ms + 5] {
                for tick_first in [false, true] {
                    let mut t = Trackpad::with_params(p);
                    t.set_config(TrackpadConfig {
                        accel: AccelCurve::Linear,
                        ..Default::default()
                    });
                    assert!(step(&mut t, vec![e(1, RawKind::Down, 120.0, 120.0, 0)], 0).is_empty());
                    assert!(
                        t.next_repaint_in(base() + Duration::from_millis(10))
                            .is_some()
                    );
                    if tick_first {
                        assert!(step(&mut t, vec![], up_ms as i64 - 1).is_empty());
                        assert!(t.tick(base() + Duration::from_millis(up_ms)).is_empty());
                    }
                    let out = step(
                        &mut t,
                        vec![e(1, RawKind::Up, 120.0, 120.0, up_ms as i64)],
                        up_ms as i64,
                    );
                    if up_ms < l_ms {
                        assert_eq!(
                            out, LEFT_CLICK,
                            "tick_first={tick_first} up={up_ms} L={l_ms}"
                        );
                    } else {
                        assert!(
                            out.is_empty(),
                            "tick_first={tick_first} up={up_ms} L={l_ms}: {out:?}"
                        );
                    }
                    assert!(step(&mut t, vec![], up_ms as i64 + 1000).is_empty());
                    assert!(t.take_haptics().is_empty(), "no long-press buzz");
                    assert!(t.local_contacts_empty());
                    // Next clean tap still works.
                    assert_eq!(
                        tap(&mut t, 2, 130.0, 130.0, up_ms as i64 + 2000),
                        LEFT_CLICK
                    );
                }
            }
        }
    }

    #[test]
    fn double_tap_no_move_two_pairs_and_chain_reset() {
        let mut t = tp();
        assert_eq!(tap(&mut t, 1, 150.0, 150.0, 0), LEFT_CLICK);
        let mut seq = vec![];
        seq.extend(step(
            &mut t,
            vec![e(2, RawKind::Down, 152.0, 150.0, 200)],
            200,
        ));
        seq.extend(step(
            &mut t,
            vec![e(2, RawKind::Move, 156.0, 150.0, 210)],
            210,
        ));
        seq.extend(step(
            &mut t,
            vec![e(2, RawKind::Up, 156.0, 150.0, 240)],
            240,
        ));
        assert_eq!(
            seq,
            [LEFT_DOWN, LEFT_UP],
            "second tap down pair, no extra Move"
        );
        let mut full = LEFT_CLICK.to_vec();
        full.extend(seq);
        assert_eq!(full, [LEFT_DOWN, LEFT_UP, LEFT_DOWN, LEFT_UP]);
        // Chain reset: a third rapid press is not SecondTapHold drag.
        assert!(step(&mut t, vec![e(3, RawKind::Down, 152.0, 150.0, 280)], 280).is_empty());
        assert!(matches!(t.state, State::TapPending { .. }));

        // Window boundaries: mint 40ms, dtime 300ms inclusive.
        for (gap, want_second) in [(39_u64, false), (40, true), (300, true), (301, false)] {
            let mut t = tp();
            tap(&mut t, 1, 150.0, 150.0, 0); // first Up at t=40
            let down_t = 40 + gap as i64;
            let out = step(
                &mut t,
                vec![e(2, RawKind::Down, 150.0, 150.0, down_t)],
                down_t,
            );
            if want_second {
                assert_eq!(out, [LEFT_DOWN], "gap={gap} enters STH");
            } else {
                assert!(out.is_empty(), "gap={gap} does not press early");
            }
        }
        // Double-tap slop boundary.
        let mut t = tp();
        tap(&mut t, 1, 150.0, 150.0, 0);
        assert!(
            step(
                &mut t,
                vec![e(2, RawKind::Down, 150.0 + 41.0, 150.0, 200)],
                200
            )
            .is_empty()
        );
    }

    #[test]
    fn system_touch_slop_param_controls_zero_drift_tap() {
        let mut p_small = params();
        p_small.touch_slop_px = 12.0;
        let mut small = Trackpad::with_params(p_small);
        let mut p_large = params();
        p_large.touch_slop_px = 60.0;
        let mut large = Trackpad::with_params(p_large);

        // 30px displacement: beyond 12px slop, inside 60px slop.
        step(&mut small, vec![e(1, RawKind::Down, 200.0, 150.0, 0)], 0);
        step(&mut large, vec![e(1, RawKind::Down, 200.0, 150.0, 0)], 0);
        step(&mut small, vec![e(1, RawKind::Move, 230.0, 150.0, 30)], 30);
        step(&mut large, vec![e(1, RawKind::Move, 230.0, 150.0, 30)], 30);
        let s_out = step(&mut small, vec![e(1, RawKind::Up, 230.0, 150.0, 60)], 60);
        let l_out = step(&mut large, vec![e(1, RawKind::Up, 230.0, 150.0, 60)], 60);
        assert_eq!(
            count_btn(&s_out, LEFT, true),
            0,
            "30px > 12px slop never taps"
        );
        assert!(l_out == LEFT_CLICK, "30px < 60px slop taps: {l_out:?}");
        assert_eq!(
            large.cursor(),
            pos2(0.5, 0.5),
            "inside slop has zero cursor drift"
        );
        assert!(small.local_contacts_empty() && large.local_contacts_empty());
    }

    #[test]
    fn cancel_mid_double_tap_drag_releases_left_once_and_never_clicks() {
        let mut t = tp();
        step(&mut t, vec![e(1, RawKind::Down, 150.0, 150.0, 0)], 0);
        assert_eq!(
            step(&mut t, vec![e(1, RawKind::Up, 150.0, 150.0, 40)], 40),
            [LEFT_DOWN, LEFT_UP]
        );
        assert_eq!(
            step(&mut t, vec![e(2, RawKind::Down, 152.0, 150.0, 100)], 100),
            [LEFT_DOWN]
        );
        step(&mut t, vec![e(2, RawKind::Move, 200.0, 160.0, 140)], 140);
        assert!(t.left_held() && matches!(t.state, State::Dragging { .. }));
        let c = step(&mut t, vec![e(2, RawKind::Cancel, 200.0, 160.0, 160)], 160);
        assert_eq!(count_btn(&c, LEFT, true), 0);
        assert_eq!(
            count_btn(&c, LEFT, false),
            1,
            "cancel sends one LEFT_UP: {c:?}"
        );
        assert!(!t.left_held());
        assert!(t.local_contacts_empty());
        assert!(step(&mut t, vec![], 2000).is_empty());
        assert!(t.tick(base() + Duration::from_millis(2500)).is_empty());
    }

    #[test]
    fn contact_rings_track_press_and_never_block_later_tap() {
        let mut t = tp();
        assert!(t.rings().is_empty());
        assert!(step(&mut t, vec![e(1, RawKind::Down, 200.0, 150.0, 0)], 0).is_empty());
        assert!(
            t.rings().iter().any(|(_, a)| *a > 0.1),
            "live contact ring visible"
        );
        let up = step(&mut t, vec![e(1, RawKind::Up, 200.0, 150.0, 40)], 40);
        assert_eq!(up, LEFT_CLICK);
        assert!(t.local_contacts_empty());
        assert!(t.tick(base() + Duration::from_millis(600)).is_empty());
        for (_, a) in t.rings() {
            assert!(
                (0.0..=0.38).contains(&a),
                "ring alpha bounded fade value: {a}"
            );
        }
        assert_eq!(tap(&mut t, 2, 210.0, 150.0, 1000), LEFT_CLICK);
        assert!(t.local_contacts_empty());
    }

    #[test]
    fn system_long_press_timeout_param_is_respected_without_buttons() {
        let mut p_short = params();
        p_short.long_press_timeout_ms = 400;
        let mut short_t = Trackpad::with_params(p_short);
        let mut p_long = params();
        p_long.long_press_timeout_ms = 800;
        let mut long_t = Trackpad::with_params(p_long);

        step(&mut short_t, vec![e(1, RawKind::Down, 120.0, 120.0, 0)], 0);
        step(&mut long_t, vec![e(1, RawKind::Down, 120.0, 120.0, 0)], 0);
        assert!(step(&mut short_t, vec![], 600).is_empty());
        assert!(step(&mut long_t, vec![], 600).is_empty());

        // At 610ms: 400ms long press consumed (no click); 800ms still taps.
        let s_up = step(
            &mut short_t,
            vec![e(1, RawKind::Up, 120.0, 120.0, 610)],
            610,
        );
        let l_up = step(&mut long_t, vec![e(1, RawKind::Up, 120.0, 120.0, 610)], 610);
        assert!(
            s_up.is_empty(),
            "past system long press emits zero mouse buttons: {s_up:?}"
        );
        assert_eq!(l_up, LEFT_CLICK, "before system long press still taps");
        assert!(short_t.take_haptics().is_empty() && long_t.take_haptics().is_empty());
        assert!(short_t.local_contacts_empty() && long_t.local_contacts_empty());
    }
}

#[cfg(test)]
mod tests_more {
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

    fn base() -> Instant {
        static B: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *B.get_or_init(Instant::now)
    }

    fn params() -> TouchParams {
        TouchParams {
            touch_slop_px: 20.0,
            double_tap_slop_px: 40.0,
            double_tap_timeout_ms: 300,
            long_press_timeout_ms: 500,
            min_double_tap_interval_ms: 40,
        }
    }

    fn tp() -> Trackpad {
        let mut t = Trackpad::with_params(params());
        t.set_config(TrackpadConfig {
            sensitivity: 1.0,
            accel: AccelCurve::Linear,
            natural_scroll: false,
            two_finger_right: true,
            haptics: true,
        });
        t
    }

    fn geom() -> Geom {
        Geom {
            area: Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0)),
            picture: Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0)),
            ui_rects: vec![Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 20.0))],
            ppp: 1.0,
        }
    }

    fn band_geom() -> Geom {
        Geom {
            area: Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0)),
            picture: Rect::from_min_max(pos2(0.0, 50.0), pos2(400.0, 250.0)),
            ui_rects: vec![],
            ppp: 1.0,
        }
    }

    fn e(id: u64, kind: RawKind, x: f32, y: f32, ms: i64) -> RawTouch {
        RawTouch {
            id,
            kind,
            px: pos2(x, y),
            time_ns: ms * 1_000_000,
        }
    }

    fn run(t: &mut Trackpad, evs: Vec<RawTouch>, ms: i64) -> Vec<Action> {
        t.feed(
            &evs,
            base() + Duration::from_millis(ms.max(0) as u64),
            &geom(),
        )
    }

    fn count_btn(out: &[Action], b: u32, d: bool) -> usize {
        out.iter()
            .filter(|a| matches!(a, Action::Button { button, down } if *button == b && *down == d))
            .count()
    }

    #[test]
    fn double_tap_hold_drag_exactly_one_down_up_and_no_lock() {
        let mut t = tp();
        assert_eq!(
            run(&mut t, vec![e(1, RawKind::Down, 150.0, 150.0, 0)], 0),
            []
        );
        assert_eq!(
            run(&mut t, vec![e(1, RawKind::Up, 150.0, 150.0, 40)], 40),
            [LD, LU]
        );
        assert_eq!(
            run(&mut t, vec![e(2, RawKind::Down, 152.0, 150.0, 100)], 100),
            [LD]
        );
        assert!(matches!(t.state, State::SecondTapHold { .. }));
        assert_eq!(t.left_held(), true);
        // Slop-internal jitter: zero MV.
        assert!(run(&mut t, vec![e(2, RawKind::Move, 165.0, 150.0, 120)], 120).is_empty());
        assert!(run(&mut t, vec![e(2, RawKind::Move, 170.0, 150.0, 130)], 130).is_empty()); // exactly 2slop? start 152, 170-152=18<20
        let mv = run(&mut t, vec![e(2, RawKind::Move, 200.0, 160.0, 140)], 140);
        assert!(mv.iter().all(|a| matches!(a, Action::Move { .. })) && !mv.is_empty());
        assert!(matches!(t.state, State::Dragging { .. }));
        // Hold beyond long press: never releases left.
        assert!(step_long(&mut t, 3000));
        assert!(t.left_held());
        let up = run(&mut t, vec![e(2, RawKind::Up, 200.0, 160.0, 3100)], 3100);
        assert_eq!(count_btn(&up, LEFT, true), 0);
        assert_eq!(
            count_btn(&up, LEFT, false),
            1,
            "one LEFT_UP on release: {up:?}"
        );
        assert!(!t.left_held());
        assert!(t.local_contacts_empty());
        // Second contact segment totals exactly one LD and one LU; no chain lock.
        assert!(run(&mut t, vec![e(3, RawKind::Down, 200.0, 160.0, 3120)], 3120).is_empty());
        assert_eq!(
            run(&mut t, vec![e(3, RawKind::Up, 200.0, 160.0, 3150)], 3150),
            [LD, LU]
        );
    }

    fn step_long(t: &mut Trackpad, ms: i64) -> bool {
        run(t, vec![], ms).is_empty()
    }

    #[test]
    fn two_finger_tap_zero_delay_both_lift_orders() {
        for second_first in [false, true] {
            let mut t = tp();
            assert!(run(&mut t, vec![e(1, RawKind::Down, 150.0, 150.0, 0)], 0).is_empty());
            assert!(run(&mut t, vec![e(2, RawKind::Down, 190.0, 150.0, 10)], 10).is_empty());
            let first_up = if second_first {
                run(&mut t, vec![e(2, RawKind::Up, 190.0, 150.0, 50)], 50)
            } else {
                run(&mut t, vec![e(1, RawKind::Up, 150.0, 150.0, 50)], 50)
            };
            assert!(first_up.is_empty(), "right click waits for LAST finger up");
            let last_up = if second_first {
                run(&mut t, vec![e(1, RawKind::Up, 150.0, 150.0, 60)], 60)
            } else {
                run(&mut t, vec![e(2, RawKind::Up, 190.0, 150.0, 60)], 60)
            };
            assert_eq!(last_up, RC, "right click immediate at last Up, no Move");
            assert!(
                run(&mut t, vec![], 60 + 280).is_empty(),
                "no 280ms timer tail"
            );
            assert!(t.local_contacts_empty());

            let mut t2 = tp();
            t2.set_config(TrackpadConfig {
                two_finger_right: false,
                ..Default::default()
            });
            run(&mut t2, vec![e(1, RawKind::Down, 150.0, 150.0, 0)], 0);
            run(&mut t2, vec![e(2, RawKind::Down, 190.0, 150.0, 10)], 10);
            run(&mut t2, vec![e(1, RawKind::Up, 150.0, 150.0, 50)], 50);
            assert!(run(&mut t2, vec![e(2, RawKind::Up, 190.0, 150.0, 60)], 60).is_empty());
            assert!(
                t2.take_local().is_empty(),
                "tfr=false never falls back to SmartZoom"
            );
        }
    }

    #[test]
    fn two_finger_tap_cancelled_by_motion_hud_or_second_finger_preemption() {
        // First finger slid beyond slop before 2nd finger touches.
        for second_first in [false, true] {
            let mut t = tp();
            run(&mut t, vec![e(1, RawKind::Down, 150.0, 150.0, 0)], 0);
            run(&mut t, vec![e(1, RawKind::Move, 220.0, 150.0, 20)], 20);
            run(&mut t, vec![e(2, RawKind::Down, 190.0, 150.0, 50)], 50);
            let mut outs = Vec::new();
            if second_first {
                outs.extend(run(&mut t, vec![e(2, RawKind::Up, 190.0, 150.0, 80)], 80));
                outs.extend(run(&mut t, vec![e(1, RawKind::Up, 220.0, 150.0, 95)], 95));
            } else {
                outs.extend(run(&mut t, vec![e(1, RawKind::Up, 220.0, 150.0, 80)], 80));
                outs.extend(run(&mut t, vec![e(2, RawKind::Up, 190.0, 150.0, 95)], 95));
            }
            assert!(
                outs.iter().all(|a| !matches!(a, Action::Button { .. })),
                "{outs:?}"
            );
            assert!(t.local_contacts_empty());
        }

        // Second finger lands on HUD (ui_rects top band y<20): cancels single tap, no right click.
        for hud_first in [false, true] {
            let mut t = tp();
            let (p1, p2) = if hud_first {
                ((150.0, 5.0), (190.0, 150.0))
            } else {
                ((150.0, 150.0), (190.0, 5.0))
            };
            run(&mut t, vec![e(1, RawKind::Down, p1.0, p1.1, 0)], 0);
            run(&mut t, vec![e(2, RawKind::Down, p2.0, p2.1, 10)], 10);
            run(&mut t, vec![e(1, RawKind::Up, p1.0, p1.1, 50)], 50);
            assert!(run(&mut t, vec![e(2, RawKind::Up, p2.0, p2.1, 60)], 60).is_empty());
            assert!(t.local_contacts_empty());
        }

        // Second finger interrupts an active double-tap left drag: releases LEFT once.
        let mut t = tp();
        run(&mut t, vec![e(1, RawKind::Down, 150.0, 150.0, 0)], 0);
        run(&mut t, vec![e(1, RawKind::Up, 150.0, 150.0, 40)], 40);
        run(&mut t, vec![e(2, RawKind::Down, 152.0, 150.0, 100)], 100);
        assert!(t.left_held());
        let out = run(&mut t, vec![e(3, RawKind::Down, 260.0, 200.0, 150)], 150);
        assert_eq!(
            count_btn(&out, LEFT, false),
            1,
            "preemption releases left once"
        );
        assert!(!t.left_held());
        let tail = run(
            &mut t,
            vec![
                e(2, RawKind::Up, 152.0, 150.0, 170),
                e(3, RawKind::Up, 260.0, 200.0, 180),
            ],
            180,
        );
        assert!(!tail.iter().any(|a| matches!(a, Action::Button { .. })));
    }

    #[test]
    fn black_band_single_never_moves_or_clicks_but_joins_multi_scroll() {
        let mut t = tp();
        let g = band_geom();
        assert!(
            t.feed(&[e(1, RawKind::Down, 200.0, 20.0, 0)], base(), &g)
                .is_empty()
        );
        assert!(
            t.feed(&[e(1, RawKind::Move, 220.0, 120.0, 30)], base(), &g)
                .is_empty()
        );
        assert!(
            t.feed(&[e(1, RawKind::Up, 220.0, 120.0, 60)], base(), &g)
                .is_empty()
        );
        assert!(t.local_contacts_empty());

        // Black band pair can scroll but never right-click.
        t.feed(&[e(1, RawKind::Down, 150.0, 20.0, 100)], base(), &g);
        t.feed(&[e(2, RawKind::Down, 170.0, 20.0, 110)], base(), &g);
        t.feed(&[e(1, RawKind::Move, 150.0, -30.0, 120)], base(), &g);
        t.feed(&[e(2, RawKind::Move, 170.0, -30.0, 125)], base(), &g);
        let mut saw_wheel = false;
        for k in 1..=3 {
            let out = t.feed(
                &[
                    e(
                        1,
                        RawKind::Move,
                        150.0,
                        -30.0 - 20.0 * k as f32,
                        130 + k as i64,
                    ),
                    e(
                        2,
                        RawKind::Move,
                        170.0,
                        -30.0 - 20.0 * k as f32,
                        131 + k as i64,
                    ),
                ],
                base(),
                &g,
            );
            saw_wheel |= out.iter().any(|a| matches!(a, Action::Wheel { .. }));
            assert!(out.iter().all(|a| matches!(a, Action::Wheel { .. })));
        }
        assert!(saw_wheel, "black band fingers participate in scroll");
        let up = t.feed(
            &[
                e(1, RawKind::Up, 150.0, -50.0, 200),
                e(2, RawKind::Up, 170.0, -50.0, 201),
            ],
            base(),
            &g,
        );
        assert!(!up.iter().any(|a| matches!(a, Action::Button { .. })));
    }

    #[test]
    fn cancel_and_palm_cancel_all_never_click_and_release_once() {
        // Cancel TP before timeout: zero output.
        let mut t = tp();
        run(&mut t, vec![e(1, RawKind::Down, 150.0, 150.0, 0)], 0);
        assert!(run(&mut t, vec![e(1, RawKind::Cancel, 150.0, 150.0, 100)], 100).is_empty());
        assert!(run(&mut t, vec![e(1, RawKind::Up, 150.0, 150.0, 110)], 110).is_empty());
        assert!(t.local_contacts_empty());

        // Cancel STH/Dragging: exactly one LU, late Up ignored.
        let mut t = tp();
        run(&mut t, vec![e(1, RawKind::Down, 150.0, 150.0, 0)], 0);
        run(&mut t, vec![e(1, RawKind::Up, 150.0, 150.0, 40)], 40);
        run(&mut t, vec![e(2, RawKind::Down, 150.0, 150.0, 100)], 100);
        let out = run(&mut t, vec![e(2, RawKind::Cancel, 150.0, 150.0, 200)], 200);
        assert_eq!(count_btn(&out, LEFT, false), 1);
        assert!(run(&mut t, vec![e(2, RawKind::Up, 150.0, 150.0, 210)], 210).is_empty());
        assert!(t.release().is_empty(), "release idempotent");
        assert!(t.local_contacts_empty());

        // Palm CancelAll cancels two-finger tap and drag cleanly.
        let mut t = tp();
        run(&mut t, vec![e(1, RawKind::Down, 150.0, 150.0, 0)], 0);
        run(&mut t, vec![e(2, RawKind::Down, 190.0, 150.0, 10)], 10);
        assert!(run(&mut t, vec![e(99, RawKind::CancelAll, 0.0, 0.0, 20)], 20).is_empty());
        assert!(
            run(
                &mut t,
                vec![
                    e(1, RawKind::Up, 150.0, 150.0, 30),
                    e(2, RawKind::Up, 190.0, 150.0, 31)
                ],
                31
            )
            .is_empty()
        );
        assert_eq!(
            tap_again(&mut t, 400),
            [LD, LU],
            "clean tap right after palm release works"
        );
    }

    fn tap_again(t: &mut Trackpad, ms: i64) -> Vec<Action> {
        let mut o = run(t, vec![e(50, RawKind::Down, 150.0, 150.0, ms)], ms);
        o.extend(run(
            t,
            vec![e(50, RawKind::Up, 150.0, 150.0, ms + 40)],
            ms + 40,
        ));
        o
    }

    #[test]
    fn scroll_pinch_dot_2slop_lock_and_direction() {
        for ns in [false, true] {
            let mut t = tp();
            t.set_config(TrackpadConfig {
                natural_scroll: ns,
                ..Default::default()
            });
            run(&mut t, vec![e(1, RawKind::Down, 150.0, 150.0, 0)], 0);
            run(&mut t, vec![e(2, RawKind::Down, 170.0, 150.0, 10)], 10);
            // Parallel up-swipe: locks Scroll at slop, lock sample emits 0 wheel.
            let lock = run(
                &mut t,
                vec![
                    e(1, RawKind::Move, 150.0, 125.0, 20),
                    e(2, RawKind::Move, 170.0, 125.0, 21),
                ],
                21,
            );
            assert!(lock.iter().all(|a| matches!(a, Action::Wheel { .. })));
            let out = run(
                &mut t,
                vec![
                    e(1, RawKind::Move, 150.0, 105.0, 30),
                    e(2, RawKind::Move, 170.0, 105.0, 31),
                ],
                31,
            );
            let wheels: Vec<i32> = out
                .iter()
                .filter_map(|a| {
                    if let Action::Wheel { dy, .. } = a {
                        Some(*dy)
                    } else {
                        None
                    }
                })
                .collect();
            assert!(!wheels.is_empty(), "locked scroll emits wheel: {out:?}");
            assert!(wheels.iter().all(|d| *d != 0));
            let expect_sign = if ns { -1 } else { 1 };
            assert!(
                wheels.iter().all(|d| d.signum() == expect_sign),
                "ns={ns} wheels={wheels:?}"
            );
            assert!(t.take_local().is_empty(), "scroll never pinches locally");

            // Count change (one finger lifts) stops scroll immediately: tail moves emit nothing.
            run(&mut t, vec![e(1, RawKind::Up, 150.0, 105.0, 40)], 40);
            let tail = run(&mut t, vec![e(2, RawKind::Move, 170.0, 60.0, 50)], 50);
            assert!(
                tail.is_empty(),
                "no inertia/tail after finger count change: {tail:?}"
            );
            assert!(
                run(&mut t, vec![e(2, RawKind::Up, 170.0, 60.0, 60)], 60).is_empty(),
                "locked scroll never right clicks"
            );
        }

        // Pinch needs >= 2*slop along separation axis when other finger still; perpendicular motion does not pinch.
        for (dx, want_pinch) in [(39.0, false), (40.0, true)] {
            let mut t = tp();
            run(&mut t, vec![e(1, RawKind::Down, 150.0, 150.0, 0)], 0);
            run(&mut t, vec![e(2, RawKind::Down, 190.0, 150.0, 10)], 10);
            run(&mut t, vec![e(2, RawKind::Move, 190.0 + dx, 150.0, 20)], 20);
            if want_pinch {
                run(
                    &mut t,
                    vec![e(2, RawKind::Move, 190.0 + dx + 10.0, 150.0, 30)],
                    30,
                );
            }
            let has_pinch = t
                .take_local()
                .iter()
                .any(|e| matches!(e, LocalEvent::Pinch { .. }));
            assert_eq!(has_pinch, want_pinch, "dx={dx} pinch={want_pinch}");
        }
        // Vertical/oblique movement that never reaches 2slop on axis locks nothing.
        {
            let mut t = tp();
            run(&mut t, vec![e(1, RawKind::Down, 150.0, 150.0, 0)], 0);
            run(&mut t, vec![e(2, RawKind::Down, 190.0, 150.0, 10)], 10);
            run(&mut t, vec![e(2, RawKind::Move, 229.0, 180.0, 20)], 20);
            run(&mut t, vec![e(2, RawKind::Move, 229.0, 190.0, 30)], 30);
            assert!(t.take_local().is_empty());
        }

        // Pinch anchors on cursor without cursor drift.
        let mut t = tp();
        t.set_cursor(pos2(0.4, 0.6));
        run(&mut t, vec![e(1, RawKind::Down, 100.0, 100.0, 0)], 0);
        run(&mut t, vec![e(2, RawKind::Down, 200.0, 100.0, 10)], 10);
        run(&mut t, vec![e(1, RawKind::Move, 50.0, 100.0, 20)], 20); // sep = +50 >= 40 locks pinch
        run(&mut t, vec![e(2, RawKind::Move, 250.0, 100.0, 30)], 30);
        let local = t.take_local();
        assert!(!local.is_empty());
        for ev in local {
            let LocalEvent::Pinch { from, to, .. } = ev else {
                panic!("pinch only: {ev:?}")
            };
            assert_eq!(from, to);
            assert!((from.x - 0.4 * 400.0).abs() < 1e-3 && (from.y - 0.6 * 300.0).abs() < 1e-3);
        }
        assert_eq!(t.cursor(), pos2(0.4, 0.6));
        assert_eq!(t.take_haptics(), vec![Haptic::Tick]);
    }

    #[test]
    fn three_finger_tap_emits_single_keyboard_toggle_and_zero_remote() {
        for order in [[1, 2, 3], [3, 1, 2], [2, 3, 1], [3, 2, 1]] {
            let mut t = tp();
            run(&mut t, vec![e(1, RawKind::Down, 140.0, 150.0, 0)], 0);
            run(&mut t, vec![e(2, RawKind::Down, 180.0, 150.0, 10)], 10);
            run(&mut t, vec![e(3, RawKind::Down, 160.0, 180.0, 20)], 20);
            let mut remote = Vec::new();
            for (i, id) in order.iter().enumerate() {
                let ms = 40 + i as i64 * 10;
                let home = match id {
                    1 => (140.0, 150.0),
                    2 => (180.0, 150.0),
                    _ => (160.0, 180.0),
                };
                remote.extend(run(
                    &mut t,
                    vec![e(*id, RawKind::Up, home.0, home.1, ms)],
                    ms,
                ));
            }
            assert!(
                remote.is_empty(),
                "three-finger tap sends no remote mouse button: {remote:?}"
            );
            assert_eq!(t.take_local(), [LocalEvent::ToggleKeyboard]);
            assert!(run(&mut t, vec![], 500).is_empty());
            assert!(t.local_contacts_empty());
        }

        // Cancelled by motion / 4th finger peak.
        for four in [false, true] {
            let mut t = tp();
            run(&mut t, vec![e(1, RawKind::Down, 140.0, 150.0, 0)], 0);
            run(&mut t, vec![e(2, RawKind::Down, 180.0, 150.0, 10)], 10);
            run(&mut t, vec![e(3, RawKind::Down, 160.0, 180.0, 20)], 20);
            if four {
                run(&mut t, vec![e(4, RawKind::Down, 200.0, 200.0, 25)], 25);
                run(&mut t, vec![e(4, RawKind::Up, 200.0, 200.0, 26)], 26);
            } else {
                run(&mut t, vec![e(3, RawKind::Move, 200.0, 180.0, 25)], 25);
            }
            for id in [1, 2, 3] {
                let home = match id {
                    1 => (140.0, 150.0),
                    2 => (180.0, 150.0),
                    _ => (160.0, 180.0),
                };
                run(
                    &mut t,
                    vec![e(id, RawKind::Up, home.0, home.1, 50 + id as i64)],
                    60,
                );
            }
            assert!(!t.take_local().contains(&LocalEvent::ToggleKeyboard));
            assert!(t.local_contacts_empty());
        }
    }

    #[test]
    fn latch_wraps_clicks_and_double_drag_and_consumes_once() {
        let ctrl = 0x07_00e0;
        let mut t = tp();
        t.set_latched(&[ctrl]);
        let mut seq = run(&mut t, vec![e(1, RawKind::Down, 150.0, 150.0, 0)], 0);
        seq.extend(run(&mut t, vec![e(1, RawKind::Up, 150.0, 150.0, 40)], 40));
        assert_eq!(
            seq,
            [
                Action::Key {
                    usage: ctrl,
                    down: true
                },
                LD,
                LU,
                Action::Key {
                    usage: ctrl,
                    down: false
                },
            ]
        );
        assert!(t.take_latch_consumed());
        assert_eq!(
            tap_again(&mut t, 200),
            [LD, LU],
            "latch only wraps once unless set again"
        );

        // Latched right click wraps RD/RU.
        t.set_latched(&[ctrl]);
        run(&mut t, vec![e(1, RawKind::Down, 150.0, 150.0, 300)], 300);
        run(&mut t, vec![e(2, RawKind::Down, 190.0, 150.0, 310)], 310);
        run(&mut t, vec![e(1, RawKind::Up, 150.0, 150.0, 330)], 330);
        let r = run(&mut t, vec![e(2, RawKind::Up, 190.0, 150.0, 340)], 340);
        assert_eq!(
            r[0],
            Action::Key {
                usage: ctrl,
                down: true
            }
        );
        assert_eq!(
            r[1],
            Action::Button {
                button: RIGHT,
                down: true
            }
        );
        assert_eq!(
            r[2],
            Action::Button {
                button: RIGHT,
                down: false
            }
        );
        assert_eq!(
            r[3],
            Action::Key {
                usage: ctrl,
                down: false
            }
        );
        assert!(t.take_latch_consumed());

        // Non-click swipe does NOT consume latch.
        t.set_latched(&[ctrl]);
        run(&mut t, vec![e(11, RawKind::Down, 250.0, 250.0, 500)], 500);
        run(&mut t, vec![e(11, RawKind::Move, 320.0, 250.0, 520)], 520);
        run(&mut t, vec![e(11, RawKind::Up, 320.0, 250.0, 540)], 540);
        assert!(!t.take_latch_consumed(), "swipe never consumes latch");

        t.set_latched(&[]);
        run(&mut t, vec![e(20, RawKind::Down, 150.0, 150.0, 600)], 600);
        run(&mut t, vec![e(20, RawKind::Up, 150.0, 150.0, 630)], 630);
        t.set_latched(&[ctrl]);
        let d2 = run(&mut t, vec![e(21, RawKind::Down, 150.0, 150.0, 680)], 680);
        assert_eq!(
            d2,
            [
                Action::Key {
                    usage: ctrl,
                    down: true
                },
                LD
            ]
        );
        let mv = run(&mut t, vec![e(21, RawKind::Move, 220.0, 150.0, 700)], 700);
        assert!(mv.iter().all(|a| matches!(a, Action::Move { .. })));
        let rel = t.release();
        assert_eq!(
            rel,
            [
                LU,
                Action::Key {
                    usage: ctrl,
                    down: false
                }
            ],
            "release pairs LU before mod UP: {rel:?}"
        );
        assert!(t.release().is_empty());
        assert!(t.local_contacts_empty());
        assert!(t.set_holding(false).is_empty());
        assert!(t.local_contacts_empty());
    }

    #[test]
    fn same_hardware_events_across_frame_partition_and_stalls_are_byte_identical() {
        let script = vec![
            e(1, RawKind::Down, 150.0, 150.0, 0),
            e(1, RawKind::Move, 160.0, 152.0, 20), // within slop
            e(1, RawKind::Up, 160.0, 152.0, 448),  // just under long press
            e(2, RawKind::Down, 160.0, 152.0, 500), // second tap hold
            e(2, RawKind::Move, 240.0, 180.0, 560),
            e(2, RawKind::Move, 260.0, 190.0, 600),
            e(2, RawKind::Up, 260.0, 190.0, 700),
            e(3, RawKind::Down, 120.0, 120.0, 1000),
            e(4, RawKind::Down, 170.0, 120.0, 1010),
            e(3, RawKind::Up, 120.0, 120.0, 1050), // 2-finger tap right
            e(4, RawKind::Up, 170.0, 120.0, 1060),
            e(5, RawKind::Down, 120.0, 200.0, 1200), // slop circle then cancel
            e(5, RawKind::Move, 126.0, 200.0, 1220),
            e(5, RawKind::Cancel, 126.0, 200.0, 1240),
            e(6, RawKind::Down, 150.0, 200.0, 1500), // scroll then lift
            e(7, RawKind::Down, 180.0, 200.0, 1510),
            e(6, RawKind::Move, 150.0, 160.0, 1520),
            e(7, RawKind::Move, 180.0, 160.0, 1525),
            e(6, RawKind::Move, 150.0, 120.0, 1540),
            e(7, RawKind::Move, 180.0, 120.0, 1545),
            e(6, RawKind::Up, 150.0, 120.0, 1600),
            e(7, RawKind::Up, 180.0, 120.0, 1610),
            e(8, RawKind::Down, 150.0, 100.0, 2000), // palm cancel-all mid-tap
            e(99, RawKind::CancelAll, 0.0, 0.0, 2050),
        ];

        // 1) One event per frame with steady 1ms ticks.
        let mut a = tp();
        let mut a_act = Vec::new();
        let mut a_loc = Vec::new();
        let mut a_hap = Vec::new();
        for (i, ev) in script.iter().enumerate() {
            a_act.extend(a.feed(
                std::slice::from_ref(ev),
                base() + Duration::from_millis(100 + i as u64 * 2),
                &geom(),
            ));
            a_loc.extend(a.take_local());
            a_hap.extend(a.take_haptics());
            a_act.extend(a.tick(base() + Duration::from_millis(101 + i as u64 * 2)));
        }

        // 2) Random chunk sizes in single frame + 3) inserted 300ms-2s stall frames between chunks.
        let mut seed = 0x1234_5678_u64;
        for stall in [false, true] {
            let mut b = tp();
            let mut b_act = Vec::new();
            let mut b_loc = Vec::new();
            let mut b_hap = Vec::new();
            let mut i = 0;
            let mut frame_ms = 100_u64;
            while i < script.len() {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let n = (seed >> 32) as usize % 5 + 1;
                let end = (i + n).min(script.len());
                let frame_now = base() + Duration::from_millis(frame_ms);
                b_act.extend(b.feed(&script[i..end], frame_now, &geom()));
                b_loc.extend(b.take_local());
                b_hap.extend(b.take_haptics());
                i = end;
                if stall {
                    // Frame rendered 300ms later at wall clock, hardware timestamps of future
                    // events are still in their own monotonic stream.
                    let stall_frame = base() + Duration::from_millis(frame_ms + 900);
                    b_act.extend(b.tick(stall_frame));
                    b_act.extend(b.feed(&[], stall_frame, &geom()));
                    frame_ms += 900;
                    b_act.extend(b.tick(base() + Duration::from_millis(frame_ms + 1500)));
                }
                frame_ms += 37;
            }
            assert_eq!(a_act, b_act, "actions identical (stall={stall})");
            assert_eq!(a_loc, b_loc, "local events identical (stall={stall})");
            assert_eq!(a_hap, b_hap, "haptics identical (stall={stall})");
        }
    }

    #[test]
    fn queue_overflow_sets_flag_and_clears() {
        let mut q = RawQueue::default();
        for i in 0..(RAW_QUEUE_CAP + 5) {
            q.push(e(1, RawKind::Move, 1.0, 1.0, i as i64));
        }
        assert!(q.overflowed);
        let (evs, over) = q.take_events();
        assert!(evs.is_empty() && over);
        assert!(!q.overflowed);
    }

    #[test]
    fn black_band_sliding_into_picture_never_clicks_or_moves() {
        let mut t = tp();
        let g = band_geom();
        for step_k in 0..=8 {
            let y = 20.0 + (150.0 - 20.0) * step_k as f32 / 8.0;
            let kind = if step_k == 0 {
                RawKind::Down
            } else {
                RawKind::Move
            };
            let out = t.feed(&[e(1, kind, 200.0, y, step_k * 20)], base(), &g);
            assert!(out.is_empty(), "black band origin never sends Move");
        }
        assert!(
            t.feed(&[e(1, RawKind::Up, 200.0, 150.0, 200)], base(), &g)
                .is_empty()
        );
        assert!(t.local_contacts_empty());
    }
}
