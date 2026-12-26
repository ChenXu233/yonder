//! Configured FPS and VBV FPS have separate roles.
use super::Rate;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const FPS_SAMPLE_INTERVAL: Duration = Duration::from_millis(800);
const DOWNSHIFT_HOLD: Duration = Duration::from_secs(4);
const BUFFER_RECONFIG_INTERVAL: Duration = Duration::from_secs(1);

/// The driver decision and the last committed decision are separate. A failed
/// reconfigure must not consume a change.
#[derive(Clone, Copy)]
pub struct Update {
    pub rate: Rate,
    pub buffer_fps: u32,
    pub control_changed: bool,
    maximum: u32,
    feedback: Option<(u32, u32)>,
}

#[derive(Clone)]
pub struct Controller {
    frames: FrameRate,
    applied: Update,
    feedback: Option<(u32, u32)>,
    last_reconfigure: Option<Instant>,
}
impl Controller {
    /// A controller whose first decision applies `rate` in full (the
    /// encoder was set up without it).
    pub fn unapplied(rate: Rate) -> Self {
        let mut controller = Self::new(rate);
        controller.applied.maximum = 0;
        controller
    }
    pub fn new(rate: Rate) -> Self {
        Self {
            frames: FrameRate::new(rate.fps),
            feedback: None,
            last_reconfigure: None,
            applied: Update {
                rate,
                buffer_fps: rate.fps,
                control_changed: false,
                maximum: rate.fps,
                feedback: None,
            },
        }
    }
    pub fn input(&mut self, timestamp: i64) {
        self.frames.input(timestamp);
    }
    pub fn decide(&mut self, rate: Rate) -> Option<Update> {
        self.decide_at(rate, Instant::now())
    }
    fn decide_at(&mut self, rate: Rate, now: Instant) -> Option<Update> {
        self.frames.set_maximum(rate.fps);
        let old = self.applied;
        let control_changed = old.maximum != rate.fps
            || old.rate.tier != rate.tier
            || old.rate.quality_target != rate.quality_target
            || old.rate.smooth != rate.smooth;
        if control_changed {
            // Apply configuration and the latest network allowance together;
            // a quality change must not spend another frame at an old rate.
            return Some(Update {
                rate: Rate {
                    fps: self.frames.configured,
                    tier: rate.tier,
                    quality_target: rate.quality_target,
                    smooth: rate.smooth,
                    ..rate
                },
                buffer_fps: old.buffer_fps.min(rate.fps).max(1),
                control_changed: true,
                maximum: rate.fps,
                feedback: None,
            });
        }
        // Settling depends on elapsed time even when feedback is unchanged.
        // Advance it before consulting the feedback cache.
        let (configured, observed) = self.frames.settings(now);
        // Only standalone VBV resizes are throttled. A bitrate or configured
        // FPS change still carries the latest input cadence to the driver.
        let resize = old.buffer_fps.abs_diff(observed) >= 10
            && self
                .last_reconfigure
                .is_none_or(|last| now.saturating_duration_since(last) >= BUFFER_RECONFIG_INTERVAL);
        let feedback = (rate.target, rate.peak);
        if !resize && old.rate.fps == configured {
            if self.feedback == Some(feedback) {
                return None;
            }
            if !bitrate_changed(old.rate.target, rate.target)
                && !bitrate_changed(old.rate.peak, rate.peak)
            {
                self.feedback = Some(feedback);
                return None;
            }
        }
        Some(Update {
            rate: Rate {
                fps: configured,
                ..rate
            },
            buffer_fps: observed,
            control_changed,
            maximum: rate.fps,
            feedback: Some(feedback),
        })
    }
    pub fn commit(&mut self, update: Update) {
        self.commit_at(update, Instant::now());
    }
    fn commit_at(&mut self, update: Update, now: Instant) {
        // A driver failure must leave the same feedback eligible for retry.
        // Control changes invalidate the old sample so the next rate decision
        // is evaluated against the newly committed FPS/quality settings.
        self.feedback = update.feedback;
        self.applied = update;
        self.last_reconfigure = Some(now);
    }
}
fn bitrate_changed(previous: u32, wanted: u32) -> bool {
    if previous == wanted {
        return false;
    }
    let (percent, absolute) = if wanted > previous {
        (10, 10_000_000)
    } else {
        (5, 5_000_000)
    };
    let difference = previous.abs_diff(wanted);
    previous == 0
        || u64::from(difference) * 100 >= u64::from(previous) * percent
        || difference >= absolute
}

#[derive(Clone)]
struct FrameRate {
    maximum: u32,
    configured: u32,
    observed: u32,
    inputs: VecDeque<i64>,
    first: Option<i64>,
    lower: VecDeque<(Instant, u32)>,
    lowering_since: Option<Instant>,
}
impl FrameRate {
    pub fn new(maximum: u32) -> Self {
        Self {
            maximum,
            configured: maximum,
            observed: maximum,
            inputs: VecDeque::new(),
            first: None,
            lower: VecDeque::new(),
            lowering_since: None,
        }
    }
    pub fn input(&mut self, time_100ns: i64) {
        if self.inputs.back().is_some_and(|&last| time_100ns <= last) {
            self.inputs.clear();
            self.first = None;
        }
        self.inputs.push_back(time_100ns);
        let first = *self.first.get_or_insert(time_100ns);
        while self.inputs.len() > 2
            && self
                .inputs
                .front()
                .is_some_and(|&t| time_100ns - t > 10_000_000)
        {
            self.inputs.pop_front();
        }
        if time_100ns - first >= 10_000_000 {
            let span = time_100ns - self.inputs[0];
            if span > 0 {
                self.observed = (((self.inputs.len() - 1) as f64 * 10_000_000.0 / span as f64)
                    .round() as u32)
                    .clamp(1, self.maximum);
            }
        }
    }
    fn set_maximum(&mut self, maximum: u32) {
        let maximum = maximum.max(1);
        if self.maximum != maximum {
            // Reset the configured tier, not the input-rate producer.
            // Raising the limit does not imply that input already reached it.
            self.maximum = maximum;
            self.configured = maximum;
            self.observed = self.observed.min(maximum);
            self.lower.clear();
            self.lowering_since = None;
        }
    }
    fn settings(&mut self, now: Instant) -> (u32, u32) {
        let maximum = self.maximum;
        let observed = self.observed.min(maximum).max(1);
        let minimum = 30.min(maximum);
        let wanted = (observed * 110).div_ceil(100).clamp(minimum, maximum);
        let tier = (minimum + (wanted - minimum).div_ceil(5) * 5).min(maximum);
        // The one-second input window rises gradually even after an abrupt
        // source-rate increase. Comparing consecutive samples for a 25% jump
        // misses that recovery and reconfigures every five FPS instead. QSV
        // starts a new coded sequence for each FPS change, creating an IDR
        // burst. Recover the requested ceiling once input outgrows the current
        // tier's headroom; retain the four-second settling rule for decreases.
        if tier > self.configured && self.configured < maximum {
            self.configured = maximum;
            self.lower.clear();
            self.lowering_since = None;
        } else if tier >= self.configured {
            self.configured = tier;
            self.lower.clear();
            self.lowering_since = None;
        } else if self
            .lower
            .back()
            .is_none_or(|&(last, _)| now.saturating_duration_since(last) >= FPS_SAMPLE_INTERVAL)
        {
            // configure_rate runs before every input. Spread the five
            // samples across the hold instead of just its last few frames.
            let since = *self.lowering_since.get_or_insert(now);
            self.lower.push_back((now, tier));
            if self.lower.len() > 5 {
                self.lower.pop_front();
            }
            if self.lower.len() >= 5 && now.saturating_duration_since(since) >= DOWNSHIFT_HOLD {
                let settling = self
                    .lower
                    .iter()
                    .zip(self.lower.iter().skip(1))
                    .all(|((_, a), (_, b))| a >= b);
                self.configured = if settling {
                    tier
                } else {
                    self.lower.iter().map(|&(_, fps)| fps).max().unwrap()
                };
                self.lower.clear();
                self.lowering_since = None;
            }
        }
        (self.configured, observed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::{encoding::QualityTarget, geometry::Tier};

    fn rate() -> Rate {
        Rate {
            target: 6_000_000,
            peak: 8_000_000,
            fps: 60,
            tier: Tier::P1080,
            quality_target: QualityTarget {
                bitrate: 8_000_000,
                fps: 60,
            },
            smooth: false,
        }
    }

    fn input_second(controller: &mut Controller, second: i64, fps: i64) {
        for frame in 1..=fps {
            controller.input(second * 10_000_000 + frame * 10_000_000 / fps);
        }
    }

    #[test]
    fn first_configuration_and_explicit_limits_bypass_the_hold() {
        let now = Instant::now();
        let mut controller = Controller::unapplied(rate());
        let initial = controller.decide_at(rate(), now).unwrap();
        assert!(initial.control_changed);
        assert_eq!(initial.buffer_fps, 60);
        assert!(controller.decide_at(rate(), now).is_some());
        controller.commit_at(initial, now);
        controller.input(0);
        assert!(controller.decide_at(rate(), now).is_none());
        let limited = Rate {
            fps: 12,
            target: 2_000_000,
            ..rate()
        };
        let lower = controller.decide_at(limited, now).unwrap();
        assert_eq!(lower.rate, limited);
        assert_eq!(lower.buffer_fps, 12);
        controller.commit_at(lower, now);
        let raised = controller.decide_at(rate(), now).unwrap();
        assert_eq!(raised.rate, rate());
        assert_eq!(raised.buffer_fps, 12);
    }

    #[test]
    fn buffer_only_changes_wait_but_network_feedback_does_not() {
        let now = Instant::now();
        let mut controller = Controller::new(rate());
        controller.input(0);
        input_second(&mut controller, 0, 51);
        assert!(controller.decide_at(rate(), now).is_none());
        input_second(&mut controller, 1, 50);
        let resize = controller.decide_at(rate(), now).unwrap();
        assert_eq!(resize.buffer_fps, 50);
        controller.commit_at(resize, now);
        input_second(&mut controller, 2, 20);
        let before = now + Duration::from_millis(999);
        assert!(controller.decide_at(rate(), before).is_none());
        let due = now + Duration::from_secs(1);
        let retry = controller.decide_at(rate(), due).unwrap();
        assert_eq!(retry.buffer_fps, 20);
        assert!(controller.decide_at(rate(), due).is_some());
        controller.commit_at(retry, due);
        input_second(&mut controller, 3, 35);
        let reduced = Rate {
            target: 5_000_000,
            ..rate()
        };
        let update = controller.decide_at(reduced, due).unwrap();
        assert_eq!(update.rate, reduced);
        assert_eq!(update.buffer_fps, 35);
    }

    #[test]
    fn late_frames_do_not_displace_earlier_samples_and_recovery_is_immediate() {
        let now = Instant::now();
        let mut controller = Controller::new(rate());
        controller.input(0);
        for (second, fps) in [20, 20, 40, 20, 20].into_iter().enumerate() {
            let at = now + Duration::from_secs(second as u64);
            input_second(&mut controller, second as i64, fps);
            if let Some(update) = controller.decide_at(rate(), at) {
                assert_eq!(update.rate.fps, if second == 4 { 45 } else { 60 });
                controller.commit_at(update, at);
            }
            if second == 3 {
                for ms in [500, 550, 600, 650, 700] {
                    assert!(
                        controller
                            .decide_at(rate(), at + Duration::from_millis(ms))
                            .is_none()
                    );
                }
            }
        }
        assert_eq!(controller.applied.rate.fps, 45);
        input_second(&mut controller, 5, 42);
        let recovered = controller
            .decide_at(rate(), now + Duration::from_secs(5))
            .unwrap();
        assert_eq!(recovered.rate.fps, 60);
    }
}
