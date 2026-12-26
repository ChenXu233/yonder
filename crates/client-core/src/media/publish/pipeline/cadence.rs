//! Use the source's own wait at native refresh, and admit only the newest
//! picture when sampling a faster display.
use std::time::{Duration, Instant};

const DOWNSAMPLE_SNAP: Duration = Duration::from_micros(600);
const WAIT_LEAD: Duration = Duration::from_micros(500);
const MAX_WAIT_SLICE: Duration = Duration::from_millis(16);

#[derive(Default)]
pub(super) struct Cadence {
    fps: u32,
    present_hz: Option<u32>,
    next: Option<Instant>,
}

impl Cadence {
    pub fn configure(&mut self, fps: u32, present_hz: Option<u32>) {
        if (self.fps, self.present_hz) != (fps, present_hz) {
            self.fps = fps;
            self.present_hz = present_hz;
            self.reset();
        }
    }

    pub fn reset(&mut self) {
        self.next = None;
    }

    fn native(&self) -> bool {
        self.present_hz.is_some_and(|hz| hz > 0 && self.fps >= hz)
    }

    fn period(&self) -> Duration {
        Duration::from_secs_f64(1.0 / f64::from(self.fps))
    }

    pub fn delay(&self, now: Instant) -> Option<Duration> {
        if self.native() {
            return None;
        }
        let remaining = self.next?.saturating_duration_since(now);
        // Give a faster monitor time to coalesce presents before doing a GPU copy.
        let delay = if self.present_hz.is_some() {
            remaining.saturating_sub(WAIT_LEAD)
        } else {
            remaining
        };
        (!delay.is_zero()).then(|| delay.min(MAX_WAIT_SLICE))
    }

    /// Bound the wait inside a shared capture source to one frame period.
    /// A cached image can be due now even when there is no new present.
    pub fn timeout(&mut self, now: Instant, cached_due: Option<Instant>) -> u32 {
        let period = self.period();
        let wait = cached_due.map_or(period, |due| {
            let deadline = self.next.map_or(due, |next| next.max(due));
            deadline.saturating_duration_since(now).min(period)
        });
        if self.present_hz.is_none() {
            // A polling source uses a slot even when it returns no picture.
            self.advance(now, Duration::ZERO);
        }
        wait.as_nanos().div_ceil(1_000_000).min(50) as u32
    }

    pub fn admit(&mut self, now: Instant) -> bool {
        if self.present_hz.is_none() {
            return true;
        }
        let snap = if self.native() {
            self.period() / 4
        } else {
            DOWNSAMPLE_SNAP
        };
        if self.next.is_some_and(|at| now + snap < at) {
            return false;
        }
        self.advance(now, snap);
        true
    }

    fn advance(&mut self, now: Instant, snap: Duration) {
        let period = self.period();
        self.next = Some(match self.next {
            Some(at) if !self.native() && at + period > now + snap => at + period,
            _ => now + period,
        });
    }

    pub fn retry_later(&mut self, now: Instant) {
        self.next = Some(now + self.period());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_refresh_has_one_wait_and_coalesces_early_updates() {
        let mut cadence = Cadence::default();
        let now = Instant::now();
        cadence.configure(60, Some(60));
        assert!(cadence.admit(now));
        let early = now + Duration::from_millis(5);
        assert_eq!(cadence.delay(early), None);
        assert!(!cadence.admit(early));
        assert_eq!(cadence.timeout(early, Some(early)), 12);
        assert!(cadence.admit(now + Duration::from_millis(16)));
    }

    #[test]
    fn downsampling_follows_planned_slots_and_skips_a_missed_period() {
        let mut cadence = Cadence::default();
        let now = Instant::now();
        cadence.configure(60, Some(540));
        assert!(cadence.admit(now));
        let next = now + cadence.period();
        assert!(cadence.delay(now).unwrap() <= MAX_WAIT_SLICE);
        assert!(!cadence.admit(next - Duration::from_millis(2)));
        assert!(cadence.admit(next - WAIT_LEAD));
        assert_eq!(cadence.next, Some(next + cadence.period()));
        let late = next + 2 * cadence.period() - WAIT_LEAD;
        assert!(cadence.admit(late));
        assert!(!cadence.admit(late));
        let stalled = next + Duration::from_secs(1);
        assert!(cadence.admit(stalled));
        assert!(!cadence.admit(stalled));
        assert_eq!(cadence.next, Some(stalled + cadence.period()));
    }

    #[test]
    fn polling_sources_keep_their_deadline_and_preroll_needs_no_second_wait() {
        let mut cadence = Cadence::default();
        let now = Instant::now();
        cadence.configure(30, None);
        assert!(cadence.timeout(now, None) > 0);
        assert!(cadence.delay(now).is_some());
        cadence.reset();
        assert_eq!(cadence.delay(now), None);
        assert_eq!(cadence.timeout(now, Some(now)), 0);
        assert!(cadence.admit(now));
        assert!(cadence.delay(now).is_some());
        cadence.configure(60, Some(60));
        assert_eq!(cadence.timeout(now, Some(now)), 0);
        assert!(cadence.admit(now));
        let idle = now + Duration::from_millis(33);
        assert_eq!(cadence.timeout(idle, Some(idle)), 0);
    }
}
