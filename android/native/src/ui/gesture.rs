//! Shared input types and the 直接触控 facade over [`super::direct_touch`].
//!
//! 触控板 has its own state machine in [`super::trackpad`] fed by hardware
//! timestamped raw touches; `Gesture` in `Mode::Trackpad` never emits touch
//! actions (it still carries the current `Mode` and cursor estimate for the UI).
//!
//! | gesture | 直接触控 | 触控板（见 `trackpad`） |
//! |---|---|---|
//! | 一指轻点 | 左键单击 | 左键单击（抬起即发，不等双击窗口） |
//! | 一指直接滑（1×） | 左键拖动 | 超 slop 后相对移动光标（补残差） |
//! | 放大后一指滑 | 平移本地画面 | 相对移动光标（视野跟随） |
//! | 放大后双击按住滑 | 左键按住拖动远端 | — |
//! | 双击第二下按住滑 | —（1× 直接滑即拖） | 左键按住拖动（无拖移锁定） |
//! | 长按不动 | 右键单击（全局仅一次） | 不触发鼠标键（消费轻点资格） |
//! | 双指捏合 | 缩放本地画面 | 以光标为锚缩放本地画面 |
//! | 双指平行滑 | 滚轮（落到双指所在窗口） | 滚轮（方向可选 Windows/Mac） |
//! | 双指双击 | 不绑定手势（用 2.5× 按钮或还原胶囊） | 不绑定手势（用 2.5× 按钮或还原胶囊） |
//! | 双指轻点 | 右键单击（抬起即发） | 右键单击（抬起即发、零延迟） |
//! | 三指轻点 | — | 呼出/收起远端软键盘 |

#[cfg(test)]
use super::direct_touch::TAP_SLOP as DIRECT_TAP_SLOP;
use super::direct_touch::{DirectConfig, DirectTouch};
use egui::{Pos2, Vec2};
use std::time::{Duration, Instant};

pub const WHEEL_UNITS_PER_POINT: f32 = 3.0;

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
            Mode::Direct => crate::i18n::viewer::panels_t(crate::i18n::lang()).mode_direct,
            Mode::Trackpad => crate::i18n::viewer::panels_t(crate::i18n::lang()).mode_trackpad,
        }
    }
    #[allow(dead_code)]
    pub fn hint(self) -> &'static str {
        match self {
            Mode::Direct => crate::i18n::viewer::panels_t(crate::i18n::lang()).mode_direct_hint,
            Mode::Trackpad => crate::i18n::viewer::panels_t(crate::i18n::lang()).mode_trackpad_hint,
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
    /// HID usage key edge (used to wrap trackpad clicks with latched modifiers).
    Key {
        usage: u32,
        down: bool,
    },
}

/// A local viewport/UI change, in picture-local screen points
/// (`screen_pos - full_picture_rect.min`) and screen deltas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LocalEvent {
    Pinch {
        from: Pos2,
        to: Pos2,
        factor: f32,
    },
    Pan {
        delta: Vec2,
    },
    #[allow(dead_code)]
    SmartZoom {
        pivot: Pos2,
    },
    ToggleKeyboard,
}

/// A light haptic cue on the phone (never sent to the host).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Haptic {
    Tick,
    Click,
    #[allow(dead_code)] // Used by haptics constant resolution and tests.
    Confirm,
    #[allow(dead_code)]
    Reject,
    ToggleOn,
    ToggleOff,
    #[allow(dead_code)]
    KeyRelease,
}

/// Direct-touch entry point; touch input is ignored in `Mode::Trackpad`.
pub struct Gesture {
    mode: Mode,
    cursor: Pos2,
    pub(crate) direct: DirectTouch,
}

impl Default for Gesture {
    fn default() -> Self {
        Self {
            mode: Mode::Direct,
            cursor: Pos2::new(0.5, 0.5),
            direct: DirectTouch::default(),
        }
    }
}

impl Gesture {
    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: Mode) -> Vec<Action> {
        if self.mode == mode {
            return Vec::new();
        }
        let out = self.direct.release();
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
        self.mode == Mode::Direct && self.direct.active()
    }

    #[allow(dead_code)]
    pub fn holding(&self) -> bool {
        self.direct.holding()
    }

    pub fn multi_touched(&self) -> bool {
        self.direct.multi_touched()
    }

    pub fn acted(&self) -> bool {
        self.direct.acted()
    }

    #[must_use]
    pub fn set_holding(&mut self, holding: bool) -> Vec<Action> {
        self.direct.set_holding(holding)
    }

    pub fn set_zoomed(&mut self, zoomed: bool) {
        self.direct.set_zoomed(zoomed);
    }

    pub fn set_gesture_options(&mut self, smart: bool, two_right: bool, haptics: bool) {
        self.direct.set_gesture_options(smart, two_right, haptics);
    }

    #[allow(dead_code)]
    pub fn set_direct_config(&mut self, config: DirectConfig) {
        self.direct.set_config(config);
    }

    pub fn take_local(&mut self) -> Vec<LocalEvent> {
        self.direct.take_local()
    }

    pub fn take_haptics(&mut self) -> Vec<Haptic> {
        self.direct.take_haptics()
    }

    pub fn next_repaint_in(&self, now: Instant) -> Option<Duration> {
        if self.mode != Mode::Direct {
            return None;
        }
        self.direct.next_repaint_in(now)
    }

    pub fn release(&mut self) -> Vec<Action> {
        self.direct.release()
    }

    pub fn down(&mut self, id: u64, at: Pos2, size: Vec2, now: Instant) -> Vec<Action> {
        if self.mode != Mode::Direct {
            return Vec::new();
        }
        self.direct.down(id, at, size, now)
    }

    pub fn moved(&mut self, id: u64, at: Pos2, size: Vec2, now: Instant) -> Vec<Action> {
        if self.mode != Mode::Direct {
            return Vec::new();
        }
        self.direct.moved(id, at, size, now)
    }

    pub fn up(&mut self, id: u64, at: Pos2, size: Vec2, now: Instant) -> Vec<Action> {
        if self.mode != Mode::Direct {
            return Vec::new();
        }
        self.direct.up(id, at, size, now)
    }

    pub fn cancel(&mut self, id: u64) -> Vec<Action> {
        if self.mode != Mode::Direct {
            return Vec::new();
        }
        self.direct.cancel(id)
    }

    pub fn tick(&mut self, now: Instant) -> Vec<Action> {
        if self.mode != Mode::Direct {
            return Vec::new();
        }
        self.direct.tick(now)
    }

    #[allow(dead_code)]
    pub(crate) fn local_contacts_empty(&self) -> bool {
        self.direct.local_contacts_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Vec2 = Vec2::new(400.0, 300.0);
    const LD: Action = Action::Button {
        button: LEFT,
        down: true,
    };
    const LU: Action = Action::Button {
        button: LEFT,
        down: false,
    };

    fn at(ms: u64) -> Instant {
        static B: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *B.get_or_init(Instant::now) + Duration::from_millis(ms)
    }

    fn point(x: f32, y: f32) -> Pos2 {
        Pos2::new(x, y)
    }

    #[test]
    fn direct_tap_and_drag_through_facade() {
        let mut g = Gesture::default();
        let pos = point(100.0, 150.0);
        let aim = Action::Move { x: 0.25, y: 0.5 };
        assert_eq!(g.down(1, pos, SIZE, at(0)), [aim]);
        assert_eq!(g.up(1, pos, SIZE, at(80)), [aim, LD, LU]);
        assert!(g.release().is_empty());
        assert!(g.local_contacts_empty());

        g.down(1, point(50.0, 50.0), SIZE, at(100));
        assert!(
            g.moved(1, point(50.0 + DIRECT_TAP_SLOP, 50.0), SIZE, at(110))
                .is_empty()
        );
        let out = g.moved(1, point(200.0, 100.0), SIZE, at(130));
        assert_eq!(out.last(), Some(&LD));
        assert_eq!(
            g.up(1, point(200.0, 100.0), SIZE, at(140)).last(),
            Some(&LU)
        );
    }

    #[test]
    fn switching_mode_releases_direct_and_trackpad_touch_is_inert_in_gesture() {
        let mut g = Gesture::default();
        g.down(1, point(100.0, 100.0), SIZE, at(0));
        g.moved(1, point(150.0, 100.0), SIZE, at(30));
        assert_eq!(g.set_mode(Mode::Trackpad), [LU]);
        assert!(!g.active());
        assert!(g.down(1, point(100.0, 100.0), SIZE, at(50)).is_empty());
        assert!(g.moved(1, point(200.0, 100.0), SIZE, at(60)).is_empty());
        assert!(g.up(1, point(200.0, 100.0), SIZE, at(80)).is_empty());
        assert!(g.tick(at(1000)).is_empty());
        assert!(g.local_contacts_empty());
        assert_eq!(g.set_mode(Mode::Direct), []);
    }

    #[test]
    fn direct_long_press_orders_stay_clean_through_facade() {
        let mut g = Gesture::default();
        g.down(1, point(100.0, 150.0), SIZE, at(0));
        assert_eq!(
            g.tick(at(450)),
            [
                Action::Button {
                    button: RIGHT,
                    down: true
                },
                Action::Button {
                    button: RIGHT,
                    down: false
                },
            ]
        );
        assert!(g.up(1, point(100.0, 150.0), SIZE, at(460)).is_empty());
        assert!(g.local_contacts_empty());
    }
}
