//! The viewer's heads-up display: whether the controls are up, and when they
//! put themselves away.
//!
//! The picture is the point of the viewer, so the controls are a HUD and not a
//! toolbar: they arrive on a tap, leave on their own, and never sit between the
//! viewer and the remote desktop for longer than they are wanted. The rules
//! live here rather than in the app so they can be checked without a device.

use std::time::{Duration, Instant};

/// How long the controls stay up after the last touch.
pub const HOLD: Duration = Duration::from_secs(4);

/// Whether the controls are showing.
#[derive(Clone, Debug)]
pub struct Hud {
    visible: bool,
    until: Instant,
}

impl Default for Hud {
    fn default() -> Self {
        // The first screen of a session is the connection itself: the controls
        // start up, so "connecting" and its cancel path are visible.
        Self::showing()
    }
}

impl Hud {
    /// Hidden, with no countdown running.
    pub fn hidden() -> Self {
        Self {
            visible: false,
            until: Instant::now(),
        }
    }

    /// Showing, with the countdown started.
    pub fn showing() -> Self {
        Self::showing_at(Instant::now())
    }

    /// [`Self::showing`] with the clock handed in, so the countdown can be
    /// checked without sleeping.
    pub fn showing_at(now: Instant) -> Self {
        Self {
            visible: true,
            until: now + HOLD,
        }
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    /// Show the controls and start the countdown over.
    pub fn show(&mut self) {
        self.show_at(Instant::now());
    }

    /// Hide the controls immediately, without toggling or running a timer.
    pub fn hide(&mut self) {
        self.visible = false;
    }

    /// [`Self::show`] with the clock handed in.
    pub fn show_at(&mut self, now: Instant) {
        self.visible = true;
        self.hold_at(now);
    }

    /// Push the countdown back to a full [`HOLD`]: a finger is on the screen,
    /// or a control was just used.
    pub fn hold(&mut self) {
        self.hold_at(Instant::now());
    }

    /// [`Self::hold`] with the clock handed in.
    pub fn hold_at(&mut self, now: Instant) {
        self.until = now + HOLD;
    }

    /// A tap on the picture. Showing, it puts the controls away — a viewer who
    /// wants a clean picture should not have to wait the countdown out.
    /// Hidden, it brings them back.
    pub fn toggle(&mut self) {
        self.toggle_at(Instant::now());
    }

    /// [`Self::toggle`] with the clock handed in.
    pub fn toggle_at(&mut self, now: Instant) {
        if self.visible {
            self.visible = false;
        } else {
            self.show_at(now);
        }
    }

    /// Hide the controls if the countdown has run out. Returns whether this
    /// call changed anything, so the caller can repaint once.
    pub fn settle(&mut self, now: Instant) -> bool {
        if self.visible && now >= self.until {
            self.visible = false;
            return true;
        }
        false
    }

    /// When the controls hide themselves. `None` while hidden: there is no
    /// deadline to wake up for.
    pub fn hides_at(&self) -> Option<Instant> {
        self.visible.then_some(self.until)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(millis: u64) -> Instant {
        Instant::now() + Duration::from_millis(millis)
    }

    /// The HUD starts up: the first thing a session draws is its own
    /// connection, and a viewer with no controls and no reason is a dead
    /// screen.
    #[test]
    fn a_new_hud_is_showing() {
        assert!(Hud::default().visible());
        assert!(!Hud::hidden().visible());
        assert!(Hud::hidden().hides_at().is_none());
    }

    /// Left alone, the controls go away on their own. This is the whole point
    /// of a HUD: the picture gets the screen back without being asked.
    #[test]
    fn the_controls_hide_themselves_when_the_countdown_runs_out() {
        let start = Instant::now();
        let mut hud = Hud::showing_at(start);
        assert!(!hud.settle(start + HOLD / 2));
        assert!(hud.visible());
        assert!(hud.settle(start + HOLD));
        assert!(!hud.visible());
        // Asking again is not a change, so the caller is not told to repaint.
        assert!(!hud.settle(start + HOLD * 2));
    }

    /// A touch pushes the countdown back rather than restarting the button
    /// under the finger: reaching for a control must not make it vanish.
    #[test]
    fn a_touch_keeps_the_controls_up() {
        let start = Instant::now();
        let mut hud = Hud::showing_at(start);
        // The finger lands a hair before the deadline and holds.
        hud.hold_at(start + HOLD - Duration::from_millis(50));
        // The original deadline passes; the new one has not.
        assert!(!hud.settle(start + HOLD + Duration::from_millis(100)));
        assert!(hud.visible());
        assert!(hud.hides_at() == Some(start + HOLD * 2 - Duration::from_millis(50)));
    }

    /// A tap on the picture toggles: once to put the controls away early,
    /// once to bring them back.
    #[test]
    fn a_tap_toggles_the_controls() {
        let start = Instant::now();
        let mut hud = Hud::showing_at(start);
        hud.toggle_at(start + Duration::from_millis(10));
        assert!(!hud.visible());
        // Hidden, there is no deadline left to wake up for.
        assert!(hud.hides_at().is_none());
        hud.toggle_at(start + Duration::from_millis(20));
        assert!(hud.visible());
        // Coming back restarts the countdown, so the tap does not land on a
        // HUD that is already about to go.
        assert_eq!(
            hud.hides_at(),
            Some(start + Duration::from_millis(20) + HOLD)
        );
    }
}
