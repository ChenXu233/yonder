//! Per-desktop input ownership. The native injector supplies physical transitions
//! and remains on its own thread, with the same state for local and brokered input.
use super::{
    locks,
    pointers::Pointers,
    wire::{Command, Event, PenPhase, PenSample, TouchContact, TouchPhase},
};
use crate::i18n::t;
use crate::media::geometry::PixelRect;
use crate::protocol::keyboard;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screen {
    pub id: i32,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}
impl Screen {
    pub fn rect(&self) -> Result<PixelRect> {
        ensure!(
            self.width > 0 && self.height > 0 && self.width <= 65536 && self.height <= 65536,
            "{}",
            t().features.input_screen_size_invalid
        );
        Ok(PixelRect {
            left: self.left,
            top: self.top,
            right: self.left.checked_add(self.width as i32).ok_or_else(|| {
                anyhow::anyhow!("{}", t().features.input_screen_coordinates_overflow)
            })?,
            bottom: self.top.checked_add(self.height as i32).ok_or_else(|| {
                anyhow::anyhow!("{}", t().features.input_screen_coordinates_overflow)
            })?,
        })
    }
}
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Geometry {
    pub current: i32,
    pub screens: Vec<Screen>,
}
impl Geometry {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.screens.len() <= 32,
            "{}",
            t().features.input_screen_count_invalid
        );
        let mut ids = std::collections::BTreeSet::new();
        for screen in &self.screens {
            screen.rect()?;
            ensure!(
                ids.insert(screen.id),
                "{}",
                t().features.input_screen_duplicate
            );
        }
        Ok(())
    }
    pub fn screen(&self, id: Option<i32>) -> Result<&Screen> {
        self.screens
            .iter()
            .find(|s| s.id == id.unwrap_or(self.current))
            .ok_or_else(|| anyhow::anyhow!("{}", t().features.input_screen_gone))
    }
}

/// A key uses either discrete transitions or whole-device reports. Its first
/// down fixes that choice until release, even across focus changes.
pub trait Injector {
    type ReportKey: Copy;

    fn report_key(&self, usage: u32) -> Option<Self::ReportKey>;
    fn keyboard_report(
        &mut self,
        changed: Self::ReportKey,
        pressed: impl Iterator<Item = Self::ReportKey>,
    ) -> Result<()>;
    fn key(&mut self, usage: u32, down: bool) -> Result<()>;
    fn locks(&self) -> [bool; 3];

    /// `buttons` is the complete post-transition device mask.
    fn button(&mut self, button: u8, down: bool, buttons: u8, keys_held: bool) -> Result<()>;
    fn relative(
        &mut self,
        x: i32,
        y: i32,
        buttons: u8,
        permitted: &impl Fn() -> bool,
    ) -> Result<()>;
    fn absolute(&mut self, position: (i32, i32), buttons: u8) -> Result<()>;
    fn wheel(&mut self, x: i32, y: i32, buttons: u8) -> Result<()>;
    fn command(
        &mut self,
        command: Command,
        keys_clear: bool,
        permitted: &impl Fn() -> bool,
    ) -> Result<()>;
    fn pointers_available(&self) -> bool;
    /// Prevent contact feedback into the viewer that originated this input.
    fn origin_at(&self, position: (i32, i32)) -> bool;

    fn failed(&self) -> bool;
    /// Discard the failed device and route outstanding releases to the system.
    fn reset_device(&mut self);
}

#[derive(Clone, Copy)]
struct HeldKey<R> {
    route: Option<R>,
    asserted: bool,
}

/// Keyboard Backspace; a stalled stream releases it early.
const BACKSPACE: u32 = keyboard::KEYBOARD | 0x2a;
/// Lower bound of the held-key timeout (§7).
pub(crate) const MIN_HOLD: Duration = Duration::from_millis(150);

pub struct State<I: Injector, P: super::pointers::Inject> {
    pub native: I,
    /// Held keys by HID usage.
    keys: BTreeMap<u32, HeldKey<I::ReportKey>>,
    buttons: u8,
    geometry: Geometry,
    last_heartbeat: Instant,
    last_input: Instant,
    last_key: Instant,
    interruptible: bool,
    interrupted: bool,
    backspace: bool,
    /// Held keys are released after this long without any INPUT frame.
    threshold: Duration,
    lock_target: Option<locks::Target>,
    last_lock: Option<Instant>,
    /// Touch contacts and the pen (synthetic pointers).
    pointers: Pointers<P>,
    /// The contact driving the left button when touch falls back to the
    /// mouse (no synthetic pointers, or aimed at the originating viewer).
    touch_mouse: Option<u8>,
    /// The button the pen holds when it falls back to the mouse.
    pen_mouse: Option<u8>,
}

impl<I: Injector, P: super::pointers::Inject> State<I, P> {
    pub fn new(native: I, pointers: P) -> Self {
        let now = Instant::now();
        Self {
            native,
            keys: BTreeMap::new(),
            buttons: 0,
            geometry: Default::default(),
            last_heartbeat: now,
            last_input: now,
            last_key: now,
            interruptible: false,
            interrupted: false,
            backspace: false,
            threshold: MIN_HOLD,
            lock_target: None,
            last_lock: None,
            pointers: Pointers::with(pointers),
            touch_mouse: None,
            pen_mouse: None,
        }
    }

    pub fn geometry(&self) -> &Geometry {
        &self.geometry
    }

    pub fn synchronize(&mut self, geometry: Geometry) -> Result<()> {
        if geometry != self.geometry {
            self.release()?;
            self.geometry = geometry;
        }
        Ok(())
    }

    pub fn close_pointers(&mut self) {
        self.pointers.close_devices();
    }

    pub fn idle(&self) -> bool {
        self.keys.is_empty() && self.buttons == 0
    }

    /// The current owner's held-key timeout, derived from its RTT.
    pub fn hold_timeout(&mut self, timeout: Duration) {
        self.threshold = timeout.clamp(MIN_HOLD, Duration::from_secs(10));
    }

    fn report(&mut self, changed: I::ReportKey) -> Result<()> {
        let pressed = self
            .keys
            .values()
            .filter(|held| held.asserted)
            .filter_map(|held| held.route);
        self.native.keyboard_report(changed, pressed)
    }

    fn key(&mut self, usage: u32, down: bool) -> Result<()> {
        if keyboard::lock_index(usage).is_some() {
            self.last_lock = Some(Instant::now());
        }
        if down {
            let route = match self.keys.get(&usage) {
                Some(held) => held.route,
                None => self.native.report_key(usage),
            };
            let key = HeldKey {
                route,
                asserted: true,
            };
            if let Some(code) = route {
                let old = self.keys.insert(usage, key);
                if let Err(error) = self.report(code) {
                    if let Some(old) = old {
                        self.keys.insert(usage, old);
                    }
                    // A timed-out driver request may already have delivered its
                    // report. Keep the new down's release obligation for recovery.
                    return Err(error);
                }
            } else {
                self.native.key(usage, true)?;
                self.keys.insert(usage, key);
            }
        } else if let Some(held) = self.keys.get(&usage).copied() {
            if !held.asserted {
                self.keys.remove(&usage);
                return Ok(());
            }
            if let Some(code) = held.route {
                self.keys.remove(&usage);
                if let Err(error) = self.report(code) {
                    self.keys.insert(usage, held);
                    return Err(error);
                }
            } else {
                self.native.key(usage, false)?;
                self.keys.remove(&usage);
            }
        }
        Ok(())
    }
    /// Apply a pending `LockState` once this participant's own lock presses
    /// have settled; one attempt per `LockState`.
    fn reconcile_locks(&mut self, permitted: &impl Fn() -> bool) -> Result<()> {
        let Some(target) = self.lock_target else {
            return Ok(());
        };
        let held = keyboard::LOCKS
            .iter()
            .any(|lock| self.keys.contains_key(lock));
        match target.due(Instant::now(), self.last_lock, held) {
            locks::Due::Wait => return Ok(()),
            locks::Due::Expired => {
                self.lock_target = None;
                return Ok(());
            }
            locks::Due::Now => self.lock_target = None,
        }
        for usage in target.corrections(self.native.locks()) {
            ensure!(permitted(), "{}", t().features.input_permission_revoked);
            self.key(usage, true)?;
            self.key(usage, false)?;
        }
        Ok(())
    }

    pub fn recover(&mut self) -> Result<()> {
        self.native.reset_device();
        for held in self.keys.values_mut() {
            held.route = None;
        }
        self.release()
    }

    fn button(&mut self, button: u8, down: bool) -> Result<()> {
        let bit = match button {
            1 => 1,
            2 => 2,
            16 => 4,
            32 => 8,
            64 => 16,
            _ => anyhow::bail!("{}", t().features.input_mouse_button_invalid),
        };
        if !down && self.buttons & bit == 0 {
            return Ok(());
        }
        let next = if down {
            self.buttons | bit
        } else {
            self.buttons & !bit
        };
        self.native
            .button(button, down, next, !self.keys.is_empty())?;
        self.buttons = next;
        Ok(())
    }

    fn absolute(&mut self, screen: Option<i32>, x: f64, y: f64) -> Result<()> {
        let r = self.geometry.screen(screen)?.rect()?;
        self.native
            .absolute(super::pointers::pixel(r, x, y), self.buttons)
    }

    fn touch(&mut self, screen: i32, contacts: &[TouchContact]) -> Result<()> {
        let rect = self.geometry.screen(Some(screen))?.rect()?;
        let synthetic = self.touch_mouse.is_none()
            && self.native.pointers_available()
            && (self.pointers.active()
                || contacts
                    .iter()
                    .find(|c| c.phase == TouchPhase::Down)
                    .is_none_or(|c| {
                        !self
                            .native
                            .origin_at(super::pointers::pixel(rect, c.x, c.y))
                    }));
        tracing::debug!(synthetic, contacts = contacts.len(), "host touch frame");
        if synthetic {
            return self.pointers.touch(rect, contacts);
        }
        // Mouse fallback: the first contact drives the left button.
        if contacts.is_empty() {
            if self.touch_mouse.take().is_some() {
                self.button(1, false)?;
            }
            return Ok(());
        }
        match self.touch_mouse {
            None => {
                if let Some(c) = contacts.iter().find(|c| c.phase == TouchPhase::Down) {
                    self.absolute(Some(screen), c.x, c.y)?;
                    self.button(1, true)?;
                    self.touch_mouse = Some(c.id);
                }
            }
            Some(id) => match contacts.iter().find(|c| c.id == id) {
                None => {
                    self.touch_mouse = None;
                    self.button(1, false)?;
                }
                Some(c) => {
                    self.absolute(Some(screen), c.x, c.y)?;
                    if matches!(c.phase, TouchPhase::Up | TouchPhase::Cancel) {
                        self.touch_mouse = None;
                        self.button(1, false)?;
                    }
                }
            },
        }
        Ok(())
    }
    fn pen(&mut self, screen: i32, samples: &[PenSample]) -> Result<()> {
        let rect = self.geometry.screen(Some(screen))?.rect()?;
        let synthetic = self.pen_mouse.is_none()
            && self.native.pointers_available()
            && (self.pointers.active()
                || samples.first().is_none_or(|s| {
                    !self
                        .native
                        .origin_at(super::pointers::pixel(rect, s.x, s.y))
                }));
        tracing::debug!(synthetic, samples = samples.len(), "host pen frame");
        if synthetic {
            return self.pointers.pen(rect, samples);
        }
        // Mouse fallback: tip = left button, barrel = right, hover = move.
        for s in samples {
            match s.phase {
                PenPhase::Hover | PenPhase::Move => self.absolute(Some(screen), s.x, s.y)?,
                PenPhase::Down => {
                    self.absolute(Some(screen), s.x, s.y)?;
                    if self.pen_mouse.is_none() {
                        let button = if s.barrel { 2 } else { 1 };
                        self.button(button, true)?;
                        self.pen_mouse = Some(button);
                    }
                }
                PenPhase::Up | PenPhase::Leave | PenPhase::Cancel => {
                    if s.phase == PenPhase::Up {
                        self.absolute(Some(screen), s.x, s.y)?;
                    }
                    if let Some(button) = self.pen_mouse.take() {
                        self.button(button, false)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Apply after the native desktop and geometry are synchronized.
    pub fn apply(&mut self, event: Event, permitted: &impl Fn() -> bool) -> Result<()> {
        ensure!(permitted(), "{}", t().features.input_permission_revoked);
        if matches!(event, Event::Heartbeat) {
            self.last_heartbeat = Instant::now();
            return Ok(());
        }
        self.last_input = Instant::now();
        match event {
            Event::Command(command) => {
                self.release()?;
                ensure!(permitted(), "{}", t().features.input_permission_revoked);
                self.native
                    .command(command, self.keys.is_empty(), permitted)?;
            }
            Event::Heartbeat => {}
            Event::Key {
                usage,
                down,
                repeat,
            } => {
                self.last_key = self.last_input;
                self.interruptible = true;
                self.interrupted = false;
                self.backspace = usage == BACKSPACE && down;
                if down
                    && !repeat
                    && let Some(target) = &mut self.lock_target
                {
                    target.pressed(usage);
                }
                // A report device repeats a held key itself.
                let reported = self
                    .keys
                    .get(&usage)
                    .is_some_and(|held| held.asserted && held.route.is_some());
                if !(repeat && reported) {
                    self.key(usage, down)?;
                }
            }
            Event::LockState {
                caps, num, scroll, ..
            } => {
                self.lock_target = Some(locks::Target::new([caps, num, scroll], Instant::now()));
                self.reconcile_locks(permitted)?;
            }
            Event::Button { button, down } => self.button(button, down)?,
            Event::Relative { x, y } => {
                ensure!(
                    x.unsigned_abs() <= 1_000_000 && y.unsigned_abs() <= 1_000_000,
                    "{}",
                    t().features.input_relative_too_large
                );

                self.native.relative(x, y, self.buttons, permitted)?;
            }
            Event::Absolute { screen, x, y } => self.absolute(screen, x, y)?,
            Event::Touch { screen, contacts } => self.touch(screen, &contacts)?,
            Event::Pen { screen, samples } => self.pen(screen, &samples)?,
            Event::PointerCancel => self.cancel_pointers()?,
            Event::Wheel { x, y } => self.native.wheel(x, y, self.buttons)?,
        }
        Ok(())
    }
    /// Lift every contact and the pen, synthetic or mouse fallback.
    fn cancel_pointers(&mut self) -> Result<()> {
        let synthetic = self.pointers.cancel();
        if self.touch_mouse.take().is_some() {
            self.button(1, false)?;
        }
        if let Some(button) = self.pen_mouse.take() {
            self.button(button, false)?;
        }
        synthetic
    }
    pub fn tick(&mut self) -> Result<()> {
        // Contacts time out regardless of the keyboard-interrupt setting.
        let quiet = self.last_heartbeat.max(self.last_input).elapsed();
        self.pointers.tick(quiet, self.threshold)?;
        if self.interruptible && !self.interrupted && !self.keys.is_empty() {
            // Heartbeats and every other INPUT frame keep held keys alive.
            let quiet = self.last_heartbeat.max(self.last_input).elapsed();
            if quiet > self.threshold
                || (self.backspace
                    && quiet > Duration::from_millis(100)
                    && self.last_key.elapsed() > Duration::from_millis(100))
            {
                self.neutral_keys(self.backspace)?;
                self.interrupted = true;
            }
        }
        self.reconcile_locks(&|| true)
    }
    pub fn release(&mut self) -> Result<()> {
        if self.native.failed() {
            return self.recover();
        }
        let mut failure = None;
        if let Err(e) = self.pointers.cancel() {
            failure = Some(e);
        }
        self.touch_mouse = None;
        self.pen_mouse = None;
        if let Err(e) = self.neutral_keys(true) {
            failure = Some(e);
        }
        for (bit, button) in [(1, 1), (2, 2), (4, 16), (8, 32), (16, 64)] {
            if self.buttons & bit != 0 {
                if let Err(e) = self.button(button, false) {
                    failure = Some(e);
                }
            }
        }
        // A pending lock correction belongs to the owner being released.
        self.lock_target = None;
        self.interruptible = false;
        self.backspace = false;
        if let Some(e) = failure {
            Err(e)
        } else {
            Ok(())
        }
    }
    fn neutral_keys(&mut self, clear: bool) -> Result<()> {
        let mut failure = None;
        for (key, held) in self.keys.clone() {
            match self.key(key, false) {
                Ok(()) if !clear => {
                    self.keys.insert(
                        key,
                        HeldKey {
                            asserted: false,
                            ..held
                        },
                    );
                }
                Ok(()) => {}
                Err(e) => failure = Some(e),
            }
        }
        if let Some(e) = failure {
            Err(e)
        } else {
            Ok(())
        }
    }
}
impl<I: Injector, P: super::pointers::Inject> Drop for State<I, P> {
    fn drop(&mut self) {
        let _ = self.release();
    }
}
