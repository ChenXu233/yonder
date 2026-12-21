//! Decoded pictures waiting for the render thread.
//!
//! Normally at most one: a newer picture replaces it, for the lowest
//! latency. Catch-up: pictures arriving right after the decoder stalled
//! (repair held them back, and they now decode in a burst) may wait, at most
//! `DEPTH`, and the render thread shows them oldest first on successive
//! refreshes, so motion continues instead of jumping straight to the newest
//! picture. Only where the display refreshes at least 1.5 times as often as
//! the stream (otherwise showing them would only add latency); the window
//! closes after a few frame intervals, and anything still waiting then is
//! dropped, so the extra latency never outlasts the stall that caused it.
//!
//! On in low-latency playback: with repairable loss it shows about three
//! quarters of the pictures that used to be skipped at an unchanged latency
//! p95; every long gap measured was a stall with nothing decoded, the same
//! with and without it. Off in cinema mode, whose playout buffer already
//! paces the pictures (no gain measured there, `docs/selftest-results.md` §19).
//!
//! Also counts how far the content advances between consecutively shown
//! pictures (RTP time), for the session summary.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Waiting pictures hold decoder display surfaces (6–8 per decoder).
const DEPTH: usize = 2;
/// Catch-up stays open this many frame intervals after a stall.
const WINDOW_INTERVALS: u32 = 4;

/// The display must refresh at least this many times per stream frame.
const REFRESH_RATIO: f64 = 1.5;

/// Content advance between consecutively shown pictures.
#[derive(Clone, Copy, Debug, Default)]
pub struct ContentSteps {
    last: Option<(u32, Instant)>,
    pub steps: u64,
    pub over_50ms: u64,
    pub over_100ms: u64,
    pub max_ms: f64,
}

impl ContentSteps {
    fn shown(&mut self, rtp_timestamp: u32, now: Instant) {
        if let Some((last, at)) = self.last {
            let step = rtp_timestamp.wrapping_sub(last);
            let ms = f64::from(step) / 90.0;
            // Far more content than time passed: another stream's timeline
            // (the picture moved between the host and the forwarder).
            let elapsed = now.duration_since(at).as_secs_f64() * 1000.0;
            if step != 0 && step < 0x8000_0000 && ms <= elapsed + OTHER_TIMELINE_MS {
                self.steps += 1;
                self.over_50ms += u64::from(ms >= 50.0);
                self.over_100ms += u64::from(ms >= 100.0);
                self.max_ms = self.max_ms.max(ms);
            }
            if elapsed >= HELD_MS {
                tracing::info!(held_ms = elapsed.round(), "picture held");
            }
        }
        self.last = Some((rtp_timestamp, now));
    }
}

/// No new picture for this long is logged (with the time, to match it with
/// what happened then; still content sends none either).
const HELD_MS: f64 = 200.0;

/// A content step this much longer than the time between the pictures is a
/// change of timeline, not a step.
const OTHER_TIMELINE_MS: f64 = 5_000.0;

/// A decoded picture with a timestamp on the 90 kHz video clock.
pub trait Picture {
    fn rtp_timestamp(&self) -> u32;
}

pub struct PresentQueue<F> {
    frames: VecDeque<F>,
    catch_up: bool,
    last_push: Option<(Instant, u32)>,
    interval: Duration,
    window: Option<Instant>,
    /// Refresh rate of the window's display; catch-up stays off unknown.
    refresh_hz: Option<u32>,
    content: ContentSteps,
    pushed: u64,
}

impl<F: Picture> PresentQueue<F> {
    pub fn new(catch_up: bool) -> Self {
        Self {
            frames: VecDeque::new(),
            catch_up,
            last_push: None,
            interval: Duration::from_micros(16_667),
            window: None,
            refresh_hz: None,
            content: ContentSteps::default(),
            pushed: 0,
        }
    }

    pub fn content(&self) -> ContentSteps {
        self.content
    }

    /// Pictures queued since creation, including ones later replaced or dropped.
    pub fn pushed(&self) -> u64 {
        self.pushed
    }

    /// A decoded picture; returns the pictures it replaces (never shown).
    pub fn push(&mut self, frame: F, now: Instant) -> Vec<F> {
        self.pushed += 1;
        if let Some((at, rtp_timestamp)) = self.last_push {
            let step = frame.rtp_timestamp().wrapping_sub(rtp_timestamp);
            let content = Duration::from_micros(u64::from(step) * 1000 / 90);
            // The content follows on (a small step): the picture was held
            // back, not lost, and more held-back pictures follow. A large
            // step (frames lost for good, as before a recovery frame) brings
            // no backlog and says nothing about the frame rate.
            let follows = step > 0 && content <= self.interval * 5 / 2;
            if follows {
                self.interval = (self.interval * 7 + content) / 8;
            }
            let gap = now.saturating_duration_since(at);
            let faster = self
                .refresh_hz
                .is_some_and(|hz| f64::from(hz) * self.interval.as_secs_f64() >= REFRESH_RATIO);
            if self.catch_up
                && faster
                && follows
                && gap >= (self.interval * 3).max(Duration::from_millis(50))
            {
                self.window = Some(now + self.interval * WINDOW_INTERVALS);
            }
        }
        self.last_push = Some((now, frame.rtp_timestamp()));
        if self.window.is_some_and(|until| now >= until) {
            self.window = None;
        }
        let mut replaced = Vec::new();
        if self.window.is_some() {
            // Keep the oldest waiting picture (motion continues from it) and
            // the newest.
            if self.frames.len() >= DEPTH {
                replaced.extend(self.frames.pop_back());
            }
        } else {
            replaced.extend(self.frames.drain(..));
        }
        self.frames.push_back(frame);
        replaced
    }

    /// The next picture to show (the oldest waiting).
    pub fn take(&mut self) -> Option<F> {
        self.frames.pop_front()
    }

    /// Put back a picture just taken when it could not be shown yet.
    pub fn restore(&mut self, frame: F) -> Option<F> {
        if self.frames.is_empty() {
            self.frames.push_back(frame);
            None
        } else {
            Some(frame)
        }
    }

    /// Drop everything waiting; returns how many.
    pub fn clear(&mut self) -> usize {
        let count = self.frames.len();
        self.frames.clear();
        count
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// The refresh rate of the display the window is on.
    pub fn set_refresh(&mut self, hz: Option<u32>) {
        self.refresh_hz = hz;
    }

    /// Catch-up on (low-latency playback) or off (cinema mode).
    pub fn set_catch_up(&mut self, on: bool) {
        if self.catch_up != on {
            tracing::debug!(on, "viewer catch-up");
            self.catch_up = on;
            if !on {
                self.window = None;
            }
        }
    }

    /// Whether a catch-up window is open (diagnostics).
    pub fn catching_up(&self, now: Instant) -> bool {
        self.window.is_some_and(|until| now < until)
    }

    /// A picture reached the screen.
    pub fn shown(&mut self, rtp_timestamp: u32) {
        self.content.shown(rtp_timestamp, Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Frame(u32);

    impl Picture for Frame {
        fn rtp_timestamp(&self) -> u32 {
            self.0
        }
    }

    fn frame(rtp_timestamp: u32) -> Frame {
        Frame(rtp_timestamp)
    }

    #[test]
    fn without_catch_up_the_newest_replaces() {
        let mut queue = PresentQueue::new(false);
        let now = Instant::now();
        assert!(queue.push(frame(0), now).is_empty());
        // A burst after a stall: each new picture replaces the waiting one.
        assert_eq!(
            queue
                .push(frame(1500), now + Duration::from_millis(200))
                .len(),
            1
        );
        assert_eq!(
            queue
                .push(frame(3000), now + Duration::from_millis(202))
                .len(),
            1
        );
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.take().unwrap().0, 3000);
    }

    #[test]
    fn after_a_stall_a_burst_waits_briefly_oldest_first() {
        let mut queue = PresentQueue::new(true);
        queue.set_refresh(Some(165));
        let mut now = Instant::now();
        let mut rtp = 0u32;
        // Steady 60 fps: nothing waits.
        for _ in 0..10 {
            assert!(queue.push(frame(rtp), now).len() <= 1);
            rtp += 1500;
            now += Duration::from_micros(16_667);
        }
        assert_eq!(queue.len(), 1);
        queue.take();
        // 120 ms with nothing decoded, then four pictures within 6 ms.
        now += Duration::from_millis(120);
        assert!(queue.push(frame(rtp), now).is_empty());
        assert!(
            queue
                .push(frame(rtp + 1500), now + Duration::from_millis(2))
                .is_empty()
        );
        // Full: the newest waiting one gives way, the oldest stays.
        let replaced = queue.push(frame(rtp + 3000), now + Duration::from_millis(4));
        assert_eq!(replaced[0].0, rtp + 1500);
        assert_eq!(queue.take().unwrap().0, rtp);
        assert_eq!(queue.take().unwrap().0, rtp + 3000);
        // After the window, the newest replaces again.
        assert!(
            queue
                .push(frame(rtp + 4500), now + Duration::from_millis(30))
                .is_empty()
        );
        assert_eq!(
            queue
                .push(frame(rtp + 6000), now + Duration::from_millis(75))
                .len(),
            1
        );
        assert_eq!(queue.len(), 1);
    }

    #[test]
    fn no_catch_up_where_the_display_is_not_faster_than_the_stream() {
        for refresh in [None, Some(60), Some(75)] {
            let mut queue = PresentQueue::new(true);
            queue.set_refresh(refresh);
            let now = Instant::now();
            queue.push(frame(0), now);
            queue.push(frame(1500), now + Duration::from_millis(16));
            queue.take();
            // A stall, then a burst: the newest replaces, as without catch-up.
            assert!(
                queue
                    .push(frame(3000), now + Duration::from_millis(150))
                    .is_empty()
            );
            assert_eq!(
                queue
                    .push(frame(4500), now + Duration::from_millis(152))
                    .len(),
                1
            );
        }
    }

    #[test]
    fn no_catch_up_when_the_frames_in_between_were_lost() {
        let mut queue = PresentQueue::new(true);
        queue.set_refresh(Some(165));
        let now = Instant::now();
        queue.push(frame(0), now);
        queue.take();
        // 110 ms later the next picture is 110 ms of content later: nothing
        // waits behind it.
        assert!(
            queue
                .push(frame(90 * 110), now + Duration::from_millis(110))
                .is_empty()
        );
        assert_eq!(
            queue
                .push(frame(90 * 110 + 1500), now + Duration::from_millis(112))
                .len(),
            1
        );
    }

    #[test]
    fn switching_to_cinema_ends_a_burst_and_replaces_waiting_frames_on_push() {
        let mut queue = PresentQueue::new(true);
        queue.set_refresh(Some(165));
        let start = Instant::now();
        let burst = start + Duration::from_millis(120);
        queue.push(frame(0), start);
        queue.take();
        queue.push(frame(1500), burst);
        queue.push(frame(3000), burst + Duration::from_millis(2));
        assert!(queue.catching_up(burst + Duration::from_millis(3)));
        queue.set_catch_up(false);
        assert!(!queue.catching_up(burst + Duration::from_millis(3)));
        let replaced = queue.push(frame(4500), burst + Duration::from_millis(4));
        assert_eq!(
            replaced.iter().map(|f| f.0).collect::<Vec<_>>(),
            [1500, 3000]
        );
        assert_eq!(queue.take().unwrap().0, 4500);
        assert_eq!(queue.pushed(), 4);
    }

    #[test]
    fn restore_after_preparing_a_surface_keeps_a_newer_picture() {
        let mut queue = PresentQueue::new(false);
        let now = Instant::now();
        queue.push(frame(0), now);
        let first = queue.take().unwrap();
        assert!(queue.restore(first).is_none());
        let first = queue.take().unwrap();
        queue.push(frame(1500), now + Duration::from_millis(16));
        assert_eq!(queue.restore(first).unwrap().0, 0);
        assert_eq!(queue.take().unwrap().0, 1500);
        assert!(queue.is_empty());
        assert_eq!(queue.pushed(), 2);
    }

    #[test]
    fn content_steps_count_jumps() {
        let mut queue = PresentQueue::<Frame>::new(false);
        for rtp in [0u32, 1500, 3000, 3000 + 90 * 120, 3000 + 90 * 120 + 1500] {
            queue.shown(rtp);
        }
        let steps = queue.content();
        assert_eq!((steps.steps, steps.over_50ms, steps.over_100ms), (4, 1, 1));
        assert!((steps.max_ms - 120.0).abs() < 0.01);
    }
}
