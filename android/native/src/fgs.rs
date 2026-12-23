#![allow(dead_code)]
// Pure-std foreground-service budget guard, notification throttle, and progress clamping.
//
// Android 15 (API 35) caps `dataSync` foreground services at 6 hours per rolling 24h
// window. Rust proactively stops the service at 5.5 hours (DEFAULT_BUDGET_MS) to avoid
// hard system timeouts.

pub const DEFAULT_BUDGET_MS: u64 = 5 * 3600_000 + 30 * 60_000;
pub const MIN_NOTIFY_INTERVAL_MS: u64 = 1000;

#[derive(Debug, Clone)]
pub struct FgBudget {
    start_ms: u64,
    budget_ms: u64,
    exhausted_notified: bool,
}

impl FgBudget {
    pub fn new(now_ms: u64, budget_ms: u64) -> Self {
        Self {
            start_ms: now_ms,
            budget_ms,
            exhausted_notified: false,
        }
    }

    pub fn remaining_ms(&self, now_ms: u64) -> u64 {
        let elapsed = now_ms.saturating_sub(self.start_ms);
        self.budget_ms.saturating_sub(elapsed)
    }

    pub fn is_exhausted(&self, now_ms: u64) -> bool {
        self.remaining_ms(now_ms) == 0
    }

    pub fn should_proactive_stop(&mut self, now_ms: u64, has_active_tasks: bool) -> bool {
        if self.exhausted_notified {
            return false;
        }
        if has_active_tasks && self.is_exhausted(now_ms) {
            self.exhausted_notified = true;
            return true;
        }
        false
    }

    pub fn reset(&mut self, now_ms: u64) {
        self.start_ms = now_ms;
        self.exhausted_notified = false;
    }
}

impl Default for ProgressThrottle {
    fn default() -> Self {
        Self::new()
    }
}

/// State tuple is `(progress, max, indeterminate)`.
#[derive(Debug, Clone)]
pub struct ProgressThrottle {
    last_notify_ms: Option<u64>,
    last_state: Option<(i64, i64, bool)>,
}

fn is_indeterminate(progress: i64, max: i64) -> bool {
    max <= 0 || progress < 0
}

fn is_complete(progress: i64, max: i64, indeterminate: bool) -> bool {
    !indeterminate && progress >= max
}

impl ProgressThrottle {
    pub fn new() -> Self {
        Self {
            last_notify_ms: None,
            last_state: None,
        }
    }

    pub fn should_emit(&mut self, now_ms: u64, progress: i64, max: i64, force: bool) -> bool {
        let indeterminate = is_indeterminate(progress, max);
        let state = (progress, max, indeterminate);
        let Some(last_ms) = self.last_notify_ms else {
            self.last_notify_ms = Some(now_ms);
            self.last_state = Some(state);
            return true;
        };
        if force {
            self.last_notify_ms = Some(now_ms);
            self.last_state = Some(state);
            return true;
        }
        // Clock moved backwards: treat as reset and emit immediately.
        if now_ms < last_ms {
            self.last_notify_ms = Some(now_ms);
            self.last_state = Some(state);
            return true;
        }
        let elapsed = now_ms - last_ms;
        let (last_p, last_m, last_ind) = self.last_state.unwrap_or((-1, -1, true));
        let mode_or_terminal_changed = last_ind != indeterminate
            || is_complete(last_p, last_m, last_ind) != is_complete(progress, max, indeterminate);
        if elapsed < MIN_NOTIFY_INTERVAL_MS {
            if mode_or_terminal_changed {
                self.last_notify_ms = Some(now_ms);
                self.last_state = Some(state);
                return true;
            }
            return false;
        }
        if self.last_state == Some(state) {
            return false;
        }
        self.last_notify_ms = Some(now_ms);
        self.last_state = Some(state);
        true
    }
}

pub fn clamp_progress(progress: i64, max: i64) -> (i64, i64, bool) {
    if max <= 0 || progress < 0 {
        (0, 0, true)
    } else {
        (progress.min(max), max, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_budget_is_5_5_hours_and_below_6_hours() {
        assert_eq!(DEFAULT_BUDGET_MS, 19_800_000);
        assert_eq!(DEFAULT_BUDGET_MS, 5 * 3_600_000 + 30 * 60_000);
        assert!(DEFAULT_BUDGET_MS < 6 * 3_600_000);
        assert_eq!(MIN_NOTIFY_INTERVAL_MS, 1000);
    }

    #[test]
    fn budget_remaining_and_exhaustion_saturate() {
        let b = FgBudget::new(1_000, DEFAULT_BUDGET_MS);
        assert_eq!(b.remaining_ms(0), DEFAULT_BUDGET_MS); // clock before start
        assert_eq!(b.remaining_ms(1_000), DEFAULT_BUDGET_MS);
        assert_eq!(b.remaining_ms(1_000 + DEFAULT_BUDGET_MS - 1), 1);
        assert!(!b.is_exhausted(1_000 + DEFAULT_BUDGET_MS - 1));
        assert_eq!(b.remaining_ms(1_000 + DEFAULT_BUDGET_MS), 0);
        assert!(b.is_exhausted(1_000 + DEFAULT_BUDGET_MS));
        assert_eq!(b.remaining_ms(u64::MAX), 0);
    }

    #[test]
    fn budget_u64_max_start_does_not_overflow() {
        let b = FgBudget::new(u64::MAX - 10, DEFAULT_BUDGET_MS);
        assert_eq!(b.remaining_ms(u64::MAX), DEFAULT_BUDGET_MS - 10);
        assert_eq!(b.remaining_ms(0), DEFAULT_BUDGET_MS);
    }

    #[test]
    fn proactive_stop_fires_once_only_with_active_tasks_until_reset() {
        let mut b = FgBudget::new(0, DEFAULT_BUDGET_MS);
        assert!(!b.should_proactive_stop(DEFAULT_BUDGET_MS - 1, true));
        assert!(b.should_proactive_stop(DEFAULT_BUDGET_MS, true));
        assert!(!b.should_proactive_stop(DEFAULT_BUDGET_MS + 1, true));
        assert!(!b.should_proactive_stop(DEFAULT_BUDGET_MS + 2, true));
        b.reset(DEFAULT_BUDGET_MS + 100);
        assert!(!b.should_proactive_stop(DEFAULT_BUDGET_MS * 2, true));
        assert!(b.should_proactive_stop(DEFAULT_BUDGET_MS * 2 + 100, true));
    }

    #[test]
    fn proactive_stop_waits_for_active_tasks_but_does_not_spam() {
        let mut b = FgBudget::new(0, 1000);
        assert!(!b.should_proactive_stop(1500, false));
        assert!(!b.should_proactive_stop(1600, false));
        assert!(b.should_proactive_stop(1700, true));
        assert!(!b.should_proactive_stop(1800, true));
        assert!(!b.should_proactive_stop(1801, false));
    }

    #[test]
    fn throttle_first_emit_always_fires() {
        let mut t = ProgressThrottle::new();
        assert!(t.should_emit(500, 10, 100, false));
    }

    #[test]
    fn throttle_suppresses_unchanged_state_after_interval() {
        let mut t = ProgressThrottle::new();
        assert!(t.should_emit(1000, 10, 100, false));
        assert!(!t.should_emit(2000, 10, 100, false));
        assert!(!t.should_emit(10_000, 10, 100, false));
        assert!(t.should_emit(10_500, 11, 100, false));
    }

    #[test]
    fn throttle_allows_changed_progress_after_interval() {
        let mut t = ProgressThrottle::new();
        assert!(t.should_emit(0, 1, 100, false));
        assert!(!t.should_emit(999, 2, 100, false));
        assert!(t.should_emit(1000, 2, 100, false));
        assert!(!t.should_emit(1999, 3, 100, false));
        assert!(t.should_emit(2000, 3, 100, false));
    }

    #[test]
    fn throttle_force_bypasses_interval_and_updates_snapshot() {
        let mut t = ProgressThrottle::new();
        assert!(t.should_emit(0, 10, 100, false));
        assert!(t.should_emit(50, 20, 100, true));
        // Snapshot updated to 20: non-force with same state suppressed.
        assert!(!t.should_emit(1500, 20, 100, false));
        assert!(t.should_emit(1500, 21, 100, true));
    }

    #[test]
    fn throttle_terminal_completion_transition_bypasses_interval() {
        let mut t = ProgressThrottle::new();
        assert!(t.should_emit(0, 99, 100, false));
        // 100ms later reaches 100/100 -> completion transition must emit.
        assert!(t.should_emit(100, 100, 100, false));
        // Same completed state later suppressed.
        assert!(!t.should_emit(2000, 100, 100, false));
        // Indeterminate -> determinate mode switch also bypasses interval.
        assert!(t.should_emit(2100, 0, 100, false));
    }

    #[test]
    fn throttle_indeterminate_flag_change_bypasses_interval() {
        let mut t = ProgressThrottle::new();
        assert!(t.should_emit(0, -1, 100, false));
        assert!(t.should_emit(10, 5, 100, false));
        assert!(!t.should_emit(20, 6, 100, false));
    }

    #[test]
    fn throttle_clock_rollback_does_not_panic_and_recovers() {
        let mut t = ProgressThrottle::new();
        assert!(t.should_emit(10_000, 1, 100, false));
        assert!(t.should_emit(5_000, 1, 100, false));
        // last_ms now 5_000: 5_500 and 6_000 keep unchanged state -> suppressed.
        assert!(!t.should_emit(5_500, 1, 100, false));
        assert!(!t.should_emit(6_000, 1, 100, false));
        assert!(t.should_emit(6_000, 2, 100, false));
        // Extreme u64 timestamps: huge elapsed does not overflow u64 subtraction;
        // unchanged state stays quiet, changed state emits, rollback to 0 emits.
        assert!(!t.should_emit(u64::MAX, 2, 100, false));
        assert!(t.should_emit(u64::MAX, 3, 100, false));
        assert!(t.should_emit(0, 3, 100, false));
    }

    #[test]
    fn clamp_progress_handles_invalid_inputs() {
        assert_eq!(clamp_progress(-1, 100), (0, 0, true));
        assert_eq!(clamp_progress(10, 0), (0, 0, true));
        assert_eq!(clamp_progress(10, -5), (0, 0, true));
        assert_eq!(clamp_progress(0, 0), (0, 0, true));
        assert_eq!(clamp_progress(i64::MIN, i64::MAX), (0, 0, true));
    }

    #[test]
    fn clamp_progress_normal_and_overflowing_progress() {
        assert_eq!(clamp_progress(0, 100), (0, 100, false));
        assert_eq!(clamp_progress(50, 100), (50, 100, false));
        assert_eq!(clamp_progress(100, 100), (100, 100, false));
        assert_eq!(clamp_progress(150, 100), (100, 100, false));
        assert_eq!(clamp_progress(i64::MAX, 100), (100, 100, false));
    }

    #[test]
    fn budget_zero_budget_exhausted_immediately() {
        let mut b = FgBudget::new(100, 0);
        assert!(b.is_exhausted(100));
        assert_eq!(b.remaining_ms(100), 0);
        assert!(b.should_proactive_stop(100, true));
        assert!(!b.should_proactive_stop(100, true));
    }
}
