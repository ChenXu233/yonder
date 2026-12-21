//! A recovered frame is not enough to erase a capture backend's failure history.
use std::time::{Duration, Instant};

/// Probe the preferred backend while the fallback keeps producing frames.
pub struct Recovery {
    attempts: u8,
    next: Instant,
    preferred_since: Option<Instant>,
}
impl Recovery {
    pub fn new(preferred: bool, now: Instant) -> Self {
        Self {
            attempts: 0,
            next: now + Duration::from_secs(10),
            preferred_since: preferred.then_some(now),
        }
    }
    pub fn due(&self, now: Instant) -> bool {
        now >= self.next
    }
    pub fn attempt(&mut self, now: Instant) {
        self.attempts = self.attempts.saturating_add(1);
        self.next = now + self.delay();
    }
    /// Call only when the preferred backend has delivered an image.
    pub fn promoted(&mut self, now: Instant) {
        self.preferred_since = Some(now);
    }
    pub fn healthy(&mut self, now: Instant) {
        if self
            .preferred_since
            .is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_secs(30))
        {
            self.attempts = 0;
        }
    }
    pub fn failed(&mut self, now: Instant) -> bool {
        let unstable = self.attempts > 0
            && self
                .preferred_since
                .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(30));
        if unstable {
            self.attempts = self.attempts.max(3);
        }
        self.preferred_since = None;
        self.next = now + self.delay();
        unstable
    }

    fn delay(&self) -> Duration {
        // Fullscreen/driver transitions can outlive a fixed retry budget without
        // changing screen identity or dimensions. Back off instead of permanently
        // disabling the preferred backend; a short-lived recovery must not cause a rapid loop.
        Duration::from_secs(match self.attempts {
            0 | 1 => 10,
            2 => 30,
            _ => 60,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_keeps_probing_with_a_capped_backoff() {
        let mut now = Instant::now();
        let mut recovery = Recovery::new(false, now);
        for seconds in [10, 10, 30, 60, 60] {
            now += Duration::from_secs(seconds);
            assert!(!recovery.due(now - Duration::from_millis(1)));
            assert!(recovery.due(now));
            recovery.attempt(now);
        }
    }

    #[test]
    fn only_sustained_preferred_capture_resets_the_backoff() {
        let now = Instant::now();
        let mut recovery = Recovery::new(true, now);
        assert!(!recovery.failed(now));
        let first = now + Duration::from_secs(10);
        recovery.attempt(first);
        recovery.promoted(first);
        let failed = first + Duration::from_secs(29);
        recovery.healthy(failed);
        assert!(recovery.failed(failed));
        assert!(!recovery.due(failed + Duration::from_secs(59)));

        let next = failed + Duration::from_secs(60);
        assert!(recovery.due(next));
        recovery.attempt(next);
        recovery.promoted(next);
        let stable = next + Duration::from_secs(30);
        recovery.healthy(stable);
        assert!(!recovery.failed(stable));
        assert!(!recovery.due(stable + Duration::from_secs(9)));
        assert!(recovery.due(stable + Duration::from_secs(10)));
    }
}
