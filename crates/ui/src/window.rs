//! Repaint scheduling for native windows. Only the adapter reads monitor and window state.
use std::time::{Duration, Instant};

pub struct Repaint<W> {
    pub window: W,
    pub generation: u64,
    pub pass: u64,
    pub when: Instant,
}

impl<W> Repaint<W> {
    /// egui can request a repaint from the pass that just finished.
    pub fn current_pass(&self, current: u64) -> bool {
        current == self.pass || current == self.pass.saturating_add(1)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Connecting,
    OpeningScreen,
    Playing,
}

/// One schedule per window. Video presentation runs on its own clock.
pub struct FrameSchedule {
    next: Option<Instant>,
    last: Option<Instant>,
    interval: Duration,
}

fn frame_interval(millihertz: Option<u32>) -> Duration {
    let rate = millihertz.filter(|rate| *rate != 0).unwrap_or(60_000);
    Duration::from_secs_f64(1000.0 / f64::from(rate))
}

impl FrameSchedule {
    pub fn new(millihertz: Option<u32>, next: Option<Instant>) -> Self {
        Self {
            next,
            last: None,
            interval: frame_interval(millihertz),
        }
    }

    pub fn set_refresh(&mut self, millihertz: Option<u32>) {
        self.interval = frame_interval(millihertz);
    }

    pub fn request<W>(
        &mut self,
        repaint: Repaint<W>,
        generation: u64,
        pass: u64,
        surface: Surface,
    ) {
        if repaint.generation != generation || !repaint.current_pass(pass) {
            return;
        }
        // Waiting animations need at most 60 Hz. Native input still gets the full display rate.
        let interval = match surface {
            Surface::Playing => self.interval,
            _ => self.interval.max(Duration::from_micros(16_667)),
        };
        let when = self
            .last
            .map_or(repaint.when, |at| repaint.when.max(at + interval));
        self.schedule(when);
    }

    fn schedule(&mut self, when: Instant) {
        self.next = Some(self.next.map_or(when, |old| old.min(when)));
    }

    pub fn begin_redraw(&mut self, now: Instant, drawable: bool, surface: Surface) -> bool {
        if !drawable {
            self.next = None;
            return false;
        }
        if let Some(earliest) = self.last.map(|at| at + self.interval)
            && now < earliest
        {
            // The connecting window also wakes for progress updates. A screen
            // window can defer the entire request to the next display refresh.
            if surface == Surface::Connecting {
                self.schedule(earliest);
            } else {
                self.next = Some(earliest);
            }
            return false;
        }
        self.frame_started(now);
        true
    }

    pub fn frame_started(&mut self, now: Instant) {
        self.next = None;
        self.last = Some(now);
    }

    pub fn clear_request(&mut self) {
        self.next = None;
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.next
    }

    pub fn take_due(&mut self, now: Instant) -> bool {
        self.next.take_if(|when| *when <= now).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_discards_old_callbacks_and_coalesces_valid_ones() {
        let now = Instant::now();
        let mut frames = FrameSchedule::new(None, None);
        let callback = |generation, pass, ms| Repaint {
            window: (),
            generation,
            pass,
            when: now + Duration::from_millis(ms),
        };
        for stale in [
            callback(4, 10, 1),
            callback(5, 8, 1),
            callback(5, u64::MAX, 1),
        ] {
            frames.request(stale, 5, 10, Surface::Connecting);
        }
        assert!(frames.deadline().is_none());
        for valid in [callback(5, 10, 40), callback(5, 9, 15), callback(5, 10, 20)] {
            frames.request(valid, 5, 10, Surface::Connecting);
        }
        let at = now + Duration::from_millis(15);
        assert_eq!(frames.deadline(), Some(at));
        assert!(!frames.take_due(now));
        assert!(frames.take_due(at));
        assert!(!frames.take_due(at));
    }

    #[test]
    fn input_and_playback_follow_the_monitor_while_spinners_are_limited() {
        let now = Instant::now();
        for surface in [
            Surface::OpeningScreen,
            Surface::Connecting,
            Surface::Playing,
        ] {
            let mut frames = FrameSchedule::new(Some(125_000), None);
            assert!(frames.begin_redraw(now, true, surface));
            frames.request(
                Repaint {
                    window: (),
                    generation: 1,
                    pass: 1,
                    when: now,
                },
                1,
                1,
                surface,
            );
            let display = now + Duration::from_millis(8);
            let waiting = now + Duration::from_micros(16_667);
            assert_eq!(
                frames.deadline(),
                Some(if surface == Surface::Playing {
                    display
                } else {
                    waiting
                })
            );
            assert!(frames.begin_redraw(display, true, surface));
            assert!(!frames.begin_redraw(display, true, surface));
            assert_eq!(frames.deadline(), Some(display + Duration::from_millis(8)));
            assert!(!frames.begin_redraw(display, false, surface));
            assert!(frames.deadline().is_none());
            frames.set_refresh(Some(0));
            assert!(!frames.begin_redraw(display + Duration::from_millis(12), true, surface));
            assert!(frames.begin_redraw(display + Duration::from_millis(17), true, surface));
        }
    }
}
