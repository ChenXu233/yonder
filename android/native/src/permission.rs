//! W-12 microphone capability gate and RECORD_AUDIO permission state machine (pure `std`).
//!
//! Standalone pre-build slice: intentionally NOT declared in `lib.rs` yet because
//! W-03 owns `lib.rs` concurrently. JNI and `StreamControlHandle` calls are left to
//! a thin adapter in `lib.rs` / `audio.rs`; all time is injected as `now_ms`.
//!
//! Integration mapping cheatsheet:
//! - `permission::NoticeLevel::{Info, Warning, Error}` maps 1:1 to `notices::NoticeLevel`
//!   (or replace the local enum below with `pub use crate::notices::NoticeLevel;`).
//! - `PermNoticeKind` -> `(NoticeCode, NoticeAction, level, persistent)`:
//!   - `Waiting`        -> (`MicPermWaiting`,        `None`,                         `Info`,    `true`)
//!   - `Retryable`      -> (`MicPermRetryable`,      `RetryMicPermission`,           `Warning`, `false`)
//!   - `Permanent`      -> (`MicPermPermanent`,      `OpenSettings`,                 `Warning`, `false`)
//!   - `Unsupported`    -> (`MicCapUnsupported`,     `None`,                         `Warning`, `false`)
//!   - `NoCapPermission`-> (`MicNoPermission`,       `None`,                         `Warning`, `false`)
//!   - `Timeout`        -> (`MicNegotiationTimeout`, `RetryMic`,                     `Warning`, `false`)
//! - Canonical queue key for all mic-permission notices is `"mic-perm"`.

// W-12 集成前由主代理挂接 lib.rs，本切片独立 rustc 编译，部分 pub API 暂未被外部引用。
#![allow(dead_code)]

pub const MIC_PERMISSION_REQUEST_CODE: i32 = 7001;
pub const NEGOTIATION_TIMEOUT_MS: i64 = 10_000;
pub const NO_DIALOG_PERMANENT_TIMEOUT_MS: i64 = 2_500;

/// Local mirror of `notices::NoticeLevel` so this file compiles standalone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MicCapInput {
    pub hello_answered: bool,
    pub mic_configured: bool,
    pub mic_available: bool,
    pub perms_known: bool,
    pub mic_cap_granted: bool,
    pub session_ready: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicCapGate {
    Ready,
    WaitNegotiation,
    BlockedNoPermission,
    UnsupportedByHost,
}

/// Pure capability gate. Priority (report 1.1 / section 1):
/// 1. `perms_known && !mic_cap_granted` -> `BlockedNoPermission` (session caps explicitly lack mic).
/// 2. `hello_answered && !mic_configured` -> `UnsupportedByHost` (SDP answer installed, still no codec).
///    Checking `hello_answered` here is essential: before SDP answer `mic_configured == false`
///    is normal and must NOT be misreported as unsupported.
/// 3. `!session_ready || !mic_available || !hello_answered` -> `WaitNegotiation`.
/// 4. Otherwise -> `Ready` (only gate allowed to trigger Android `RECORD_AUDIO` prompt).
pub fn classify_mic_capability(input: MicCapInput) -> MicCapGate {
    if input.perms_known && !input.mic_cap_granted {
        return MicCapGate::BlockedNoPermission;
    }
    if input.hello_answered && !input.mic_configured {
        return MicCapGate::UnsupportedByHost;
    }
    if !input.session_ready || !input.mic_available || !input.hello_answered {
        return MicCapGate::WaitNegotiation;
    }
    MicCapGate::Ready
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermPhase {
    NotAsked,
    Requesting,
    Granted,
    DeniedRetryable,
    DeniedPermanent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PermissionProbe {
    pub granted: bool,
    pub rationale: bool,
    pub window_focused: bool,
}

impl PermissionProbe {
    pub const fn granted() -> Self {
        Self {
            granted: true,
            rationale: false,
            window_focused: true,
        }
    }

    pub const fn denied(rationale: bool, window_focused: bool) -> Self {
        Self {
            granted: false,
            rationale,
            window_focused,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermNoticeKind {
    Waiting,
    Retryable,
    Permanent,
    Unsupported,
    NoCapPermission,
    Timeout,
}

/// Permission warnings never use red `Error`; only Waiting is Info, the rest Warning.
pub fn perm_notice_level(kind: PermNoticeKind) -> NoticeLevel {
    match kind {
        PermNoticeKind::Waiting => NoticeLevel::Info,
        PermNoticeKind::Retryable
        | PermNoticeKind::Permanent
        | PermNoticeKind::Unsupported
        | PermNoticeKind::NoCapPermission
        | PermNoticeKind::Timeout => NoticeLevel::Warning,
    }
}

/// Only the Waiting notice is persistent while its condition holds.
pub fn perm_notice_is_persistent(kind: PermNoticeKind) -> bool {
    matches!(kind, PermNoticeKind::Waiting)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermNoticeAction {
    None,
    RetryPermission,
    OpenSettings,
    RetryEnable,
}

pub fn perm_notice_action(kind: PermNoticeKind) -> PermNoticeAction {
    match kind {
        PermNoticeKind::Waiting | PermNoticeKind::Unsupported | PermNoticeKind::NoCapPermission => {
            PermNoticeAction::None
        }
        PermNoticeKind::Retryable => PermNoticeAction::RetryPermission,
        PermNoticeKind::Permanent => PermNoticeAction::OpenSettings,
        PermNoticeKind::Timeout => PermNoticeAction::RetryEnable,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionDecision {
    None,
    RequestPerm,
    OpenSettings,
    EnableMic,
    Notice(PermNoticeKind),
}

/// Result of `on_enable_click` / `tick` / `cancel_pending`.
///
/// Caller contract (in order):
/// 1. If `dismiss_mic_perm_notice` is true, call `queue.dismiss_key("mic-perm")`.
/// 2. If `notice` is `Some(kind)`, upsert `"mic-perm"` using `perm_notice_level(kind)`,
///    `perm_notice_is_persistent(kind)` and `perm_notice_action(kind)`.
/// 3. Execute side-effect `decision` (`RequestPerm` -> JNI `requestPermissions` with
///    `MIC_PERMISSION_REQUEST_CODE`; `EnableMic` -> `set_microphone_enabled(true)`;
///    `OpenSettings` -> JNI `open_app_details_settings`; `None` and `Notice(_)` have
///    no extra side effect because the notice is already in `notice`).
///
/// Invariant: `decision == Notice(kind)` iff `notice == Some(kind)` (same `kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PermissionOutcome {
    pub decision: PermissionDecision,
    pub notice: Option<PermNoticeKind>,
    pub dismiss_mic_perm_notice: bool,
}

impl Default for PermissionOutcome {
    fn default() -> Self {
        Self::idle()
    }
}

impl PermissionOutcome {
    pub const fn idle() -> Self {
        Self {
            decision: PermissionDecision::None,
            notice: None,
            dismiss_mic_perm_notice: false,
        }
    }

    fn notice_only(kind: PermNoticeKind) -> Self {
        Self {
            decision: PermissionDecision::Notice(kind),
            notice: Some(kind),
            dismiss_mic_perm_notice: true,
        }
    }

    fn command(
        decision: PermissionDecision,
        notice: Option<PermNoticeKind>,
        dismiss: bool,
    ) -> Self {
        Self {
            decision,
            notice,
            dismiss_mic_perm_notice: dismiss,
        }
    }

    pub fn is_idle(&self) -> bool {
        *self == Self::idle()
    }
}

#[derive(Clone, Debug)]
pub struct PermissionMachine {
    pub phase: PermPhase,
    pub requested_once: bool,
    pub request_started_ms: i64,
    pub settings_return_pending: bool,
    pub pending_mic_enable: bool,
    pub wait_started_ms: i64,
    pub waiting_on_gate: bool,
    saw_unfocused_during_request: bool,
}

impl Default for PermissionMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl PermissionMachine {
    pub fn new() -> Self {
        Self {
            phase: PermPhase::NotAsked,
            requested_once: false,
            request_started_ms: 0,
            settings_return_pending: false,
            pending_mic_enable: false,
            wait_started_ms: 0,
            waiting_on_gate: false,
            saw_unfocused_during_request: false,
        }
    }

    /// Whether caller should poll JNI every 150-200ms (and immediately on focus/resume).
    pub fn needs_poll(&self) -> bool {
        self.pending_mic_enable
            || self.phase == PermPhase::Requesting
            || self.settings_return_pending
    }

    /// Session close / stop_input reset: clears all pending intent and request state.
    /// `requested_once` and a `DeniedPermanent` phase persist across sessions so a
    /// permanent denial is never re-treated as a first-time prompt.
    pub fn reset(&mut self) {
        let keep_permanent = self.phase == PermPhase::DeniedPermanent;
        self.phase = if keep_permanent {
            PermPhase::DeniedPermanent
        } else {
            PermPhase::NotAsked
        };
        self.pending_mic_enable = false;
        self.settings_return_pending = false;
        self.waiting_on_gate = false;
        self.wait_started_ms = 0;
        self.request_started_ms = 0;
        self.saw_unfocused_during_request = false;
    }

    /// User tapped cancel on the pending mic badge: drop auto-enable intent.
    pub fn cancel_pending(&mut self) -> PermissionOutcome {
        let had_notice = self.pending_mic_enable || self.settings_return_pending;
        self.pending_mic_enable = false;
        self.settings_return_pending = false;
        self.waiting_on_gate = false;
        PermissionOutcome::command(PermissionDecision::None, None, had_notice)
    }

    /// User tapped the OpenSettings action on a notice. Caller performs JNI settings intent.
    pub fn on_settings_clicked(&mut self) -> PermissionDecision {
        self.settings_return_pending = true;
        self.pending_mic_enable = true;
        self.waiting_on_gate = false;
        self.saw_unfocused_during_request = false;
        PermissionDecision::OpenSettings
    }

    /// Passive sync for non-polling moments (e.g. resume/focus probe after external
    /// settings change with no pending intent). Never emits `EnableMic`.
    pub fn sync_passive_grant(&mut self, probe: PermissionProbe) -> bool {
        if probe.granted && !self.needs_poll() && self.phase != PermPhase::Granted {
            self.phase = PermPhase::Granted;
            return true;
        }
        false
    }

    /// Mic toggle-on click. Caller passes current JNI `probe` and capability `gate`.
    pub fn on_enable_click(
        &mut self,
        now_ms: i64,
        probe: PermissionProbe,
        gate: MicCapGate,
    ) -> PermissionOutcome {
        match gate {
            MicCapGate::BlockedNoPermission => {
                self.clear_intent();
                return PermissionOutcome::notice_only(PermNoticeKind::NoCapPermission);
            }
            MicCapGate::UnsupportedByHost => {
                self.clear_intent();
                return PermissionOutcome::notice_only(PermNoticeKind::Unsupported);
            }
            MicCapGate::WaitNegotiation => {
                if !(self.pending_mic_enable && self.waiting_on_gate) {
                    self.wait_started_ms = now_ms;
                }
                self.pending_mic_enable = true;
                self.waiting_on_gate = true;
                self.settings_return_pending = false;
                return PermissionOutcome::notice_only(PermNoticeKind::Waiting);
            }
            MicCapGate::Ready => {}
        }

        self.waiting_on_gate = false;

        if probe.granted {
            self.phase = PermPhase::Granted;
            self.pending_mic_enable = false;
            self.settings_return_pending = false;
            return PermissionOutcome::command(PermissionDecision::EnableMic, None, true);
        }

        // Already requesting with dialog in flight: double click must not stack prompts.
        if self.phase == PermPhase::Requesting && !self.settings_return_pending {
            return PermissionOutcome::idle();
        }

        // Permanent denial: only trust rationale=false after requested_once (first-time
        // request can legitimately report rationale=false on Android).
        if self.phase == PermPhase::DeniedPermanent
            || (self.requested_once && !probe.rationale && probe.window_focused)
        {
            self.phase = PermPhase::DeniedPermanent;
            self.clear_intent();
            return PermissionOutcome::notice_only(PermNoticeKind::Permanent);
        }

        self.begin_request(now_ms)
    }

    /// Poll tick (every 150-200ms while `needs_poll()`, plus immediate on focus/resume).
    /// Outside active periods this is a pure no-op returning `PermissionOutcome::idle()`.
    ///
    /// Denial decision rules while `phase == Requesting` and `window_focused == true`:
    /// - `rationale == true`: `DeniedRetryable`, immediately clears `pending_mic_enable`
    ///   so ticks never auto-reprompt; only user tapping Retry re-requests.
    /// - `rationale == false`: `DeniedPermanent` only if (a) we observed window unfocused
    ///   during this request (dialog really appeared and has now closed back to focus), OR
    ///   (b) never saw unfocused but >= `NO_DIALOG_PERMANENT_TIMEOUT_MS` (2500ms) elapsed
    ///   since request start (ROM suppressed dialog for already-permanent denial). Inside
    ///   the grace window we stay `Requesting` without re-issuing `RequestPerm`. Once
    ///   `DeniedPermanent` is set, pending is cleared so nothing auto-loops.
    pub fn tick(
        &mut self,
        now_ms: i64,
        probe: PermissionProbe,
        gate: MicCapGate,
    ) -> PermissionOutcome {
        if !self.needs_poll() {
            return PermissionOutcome::idle();
        }

        // 1. Waiting on capability negotiation (system dialog not requested yet).
        if self.waiting_on_gate && self.pending_mic_enable {
            match gate {
                MicCapGate::BlockedNoPermission => {
                    self.clear_intent();
                    return PermissionOutcome::notice_only(PermNoticeKind::NoCapPermission);
                }
                MicCapGate::UnsupportedByHost => {
                    self.clear_intent();
                    return PermissionOutcome::notice_only(PermNoticeKind::Unsupported);
                }
                MicCapGate::WaitNegotiation => {
                    if now_ms.saturating_sub(self.wait_started_ms) >= NEGOTIATION_TIMEOUT_MS {
                        self.clear_intent();
                        return PermissionOutcome::notice_only(PermNoticeKind::Timeout);
                    }
                    return PermissionOutcome::idle();
                }
                MicCapGate::Ready => {
                    self.waiting_on_gate = false;
                    return self.on_enable_click(now_ms, probe, MicCapGate::Ready);
                }
            }
        }

        // 2. Granted in JNI.
        if probe.granted {
            let had_intent = self.pending_mic_enable || self.settings_return_pending;
            self.phase = PermPhase::Granted;
            self.pending_mic_enable = false;
            self.settings_return_pending = false;
            self.waiting_on_gate = false;
            if had_intent {
                // Session caps could have been revoked while settings page was open.
                match gate {
                    MicCapGate::BlockedNoPermission => {
                        return PermissionOutcome::notice_only(PermNoticeKind::NoCapPermission);
                    }
                    MicCapGate::UnsupportedByHost => {
                        return PermissionOutcome::notice_only(PermNoticeKind::Unsupported);
                    }
                    _ => {}
                }
                return PermissionOutcome::command(PermissionDecision::EnableMic, None, true);
            }
            // Intent consumed/cancelled: sync phase and clear Waiting, never auto-enable.
            return PermissionOutcome::command(PermissionDecision::None, None, true);
        }

        // 3. Returning from system app settings page.
        if self.settings_return_pending {
            if !probe.window_focused {
                // Still on the settings activity; keep waiting quietly.
                return PermissionOutcome::idle();
            }
            self.phase = PermPhase::DeniedPermanent;
            self.clear_intent();
            return PermissionOutcome::notice_only(PermNoticeKind::Permanent);
        }

        // 4. System permission request in flight.
        if self.phase == PermPhase::Requesting {
            if !probe.window_focused {
                // Dialog holds focus: never judge denial while unfocused.
                self.saw_unfocused_during_request = true;
                return PermissionOutcome::idle();
            }
            if probe.rationale {
                self.phase = PermPhase::DeniedRetryable;
                self.clear_intent();
                return PermissionOutcome::notice_only(PermNoticeKind::Retryable);
            }
            let elapsed = now_ms.saturating_sub(self.request_started_ms);
            if self.saw_unfocused_during_request || elapsed >= NO_DIALOG_PERMANENT_TIMEOUT_MS {
                self.phase = PermPhase::DeniedPermanent;
                self.clear_intent();
                return PermissionOutcome::notice_only(PermNoticeKind::Permanent);
            }
            return PermissionOutcome::idle();
        }

        PermissionOutcome::idle()
    }

    fn clear_intent(&mut self) {
        self.pending_mic_enable = false;
        self.settings_return_pending = false;
        self.waiting_on_gate = false;
    }

    fn begin_request(&mut self, now_ms: i64) -> PermissionOutcome {
        self.phase = PermPhase::Requesting;
        self.pending_mic_enable = true;
        self.requested_once = true;
        self.request_started_ms = now_ms;
        self.settings_return_pending = false;
        self.waiting_on_gate = false;
        self.saw_unfocused_during_request = false;
        PermissionOutcome::command(
            PermissionDecision::RequestPerm,
            Some(PermNoticeKind::Waiting),
            true,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready_input() -> MicCapInput {
        MicCapInput {
            hello_answered: true,
            mic_configured: true,
            mic_available: true,
            perms_known: true,
            mic_cap_granted: true,
            session_ready: true,
        }
    }

    fn fresh_machine() -> PermissionMachine {
        PermissionMachine::new()
    }

    #[test]
    fn mic_cap_gate_full_64_combination_matrix() {
        for bits in 0u32..64 {
            let input = MicCapInput {
                hello_answered: bits & 1 != 0,
                mic_configured: bits & 2 != 0,
                mic_available: bits & 4 != 0,
                perms_known: bits & 8 != 0,
                mic_cap_granted: bits & 16 != 0,
                session_ready: bits & 32 != 0,
            };
            let expected = if input.perms_known && !input.mic_cap_granted {
                MicCapGate::BlockedNoPermission
            } else if input.hello_answered && !input.mic_configured {
                MicCapGate::UnsupportedByHost
            } else if !input.session_ready || !input.mic_available || !input.hello_answered {
                MicCapGate::WaitNegotiation
            } else {
                MicCapGate::Ready
            };
            assert_eq!(classify_mic_capability(input), expected, "bits={bits:b}");
        }
    }

    #[test]
    fn mic_cap_gate_priorities_and_hello_not_answered_not_unsupported() {
        // No session cap beats unsupported and beats session not ready.
        let mut i = ready_input();
        i.mic_cap_granted = false;
        i.mic_configured = false;
        i.session_ready = false;
        assert_eq!(classify_mic_capability(i), MicCapGate::BlockedNoPermission);

        // HELLO not answered yet: mic_configured=false is normal -> WaitNegotiation, never UnsupportedByHost.
        let mut i = ready_input();
        i.hello_answered = false;
        i.mic_configured = false;
        assert_eq!(classify_mic_capability(i), MicCapGate::WaitNegotiation);

        // HELLO/SDP answered but codec still not configured -> UnsupportedByHost even if !session_ready.
        let mut i = ready_input();
        i.mic_configured = false;
        i.session_ready = false;
        assert_eq!(classify_mic_capability(i), MicCapGate::UnsupportedByHost);

        // perms_known=false (caps None not delivered yet) is not BlockedNoPermission.
        let mut i = ready_input();
        i.perms_known = false;
        assert_eq!(classify_mic_capability(i), MicCapGate::Ready);

        // mic_available false after negotiation -> WaitNegotiation.
        let mut i = ready_input();
        i.mic_available = false;
        assert_eq!(classify_mic_capability(i), MicCapGate::WaitNegotiation);
    }

    #[test]
    fn perm_notice_level_never_error_and_persistent_flags() {
        for kind in [
            PermNoticeKind::Waiting,
            PermNoticeKind::Retryable,
            PermNoticeKind::Permanent,
            PermNoticeKind::Unsupported,
            PermNoticeKind::NoCapPermission,
            PermNoticeKind::Timeout,
        ] {
            assert_ne!(
                perm_notice_level(kind),
                NoticeLevel::Error,
                "{kind:?} must not be red Error"
            );
        }
        assert_eq!(
            perm_notice_level(PermNoticeKind::Waiting),
            NoticeLevel::Info
        );
        assert_eq!(
            perm_notice_level(PermNoticeKind::Retryable),
            NoticeLevel::Warning
        );
        assert_eq!(
            perm_notice_level(PermNoticeKind::Permanent),
            NoticeLevel::Warning
        );
        assert!(perm_notice_is_persistent(PermNoticeKind::Waiting));
        assert!(!perm_notice_is_persistent(PermNoticeKind::Permanent));
        assert_eq!(
            perm_notice_action(PermNoticeKind::Retryable),
            PermNoticeAction::RetryPermission
        );
        assert_eq!(
            perm_notice_action(PermNoticeKind::Permanent),
            PermNoticeAction::OpenSettings
        );
    }

    #[test]
    fn mic_cap_gate_skips_perm_when_unsupported_or_ungranted() {
        for (gate, expected_kind) in [
            (
                MicCapGate::BlockedNoPermission,
                PermNoticeKind::NoCapPermission,
            ),
            (MicCapGate::UnsupportedByHost, PermNoticeKind::Unsupported),
        ] {
            let mut m = fresh_machine();
            let out = m.on_enable_click(100, PermissionProbe::denied(false, true), gate);
            assert_eq!(out.decision, PermissionDecision::Notice(expected_kind));
            assert_eq!(out.notice, Some(expected_kind));
            assert!(
                !m.pending_mic_enable,
                "blocked gate must not pend auto enable"
            );
            assert!(!m.requested_once, "must not mark requested_once");
            assert_eq!(m.phase, PermPhase::NotAsked);
            assert_ne!(out.decision, PermissionDecision::RequestPerm);
            // Even if Android permission was already granted, gate block still wins on click.
            let out2 = m.on_enable_click(200, PermissionProbe::granted(), gate);
            assert_ne!(out2.decision, PermissionDecision::EnableMic);
            assert_eq!(out2.notice, Some(expected_kind));
        }
    }

    #[test]
    fn perm_allow_on_click_no_dialog() {
        let mut m = fresh_machine();
        let out = m.on_enable_click(1_000, PermissionProbe::granted(), MicCapGate::Ready);
        assert_eq!(out.decision, PermissionDecision::EnableMic);
        assert_eq!(out.notice, None);
        assert!(out.dismiss_mic_perm_notice);
        assert_eq!(m.phase, PermPhase::Granted);
        assert!(!m.pending_mic_enable && !m.settings_return_pending);
        assert!(!m.needs_poll());
    }

    #[test]
    fn perm_allow_poll_auto_enables_once_without_second_click() {
        let mut m = fresh_machine();
        let click = m.on_enable_click(
            1_000,
            PermissionProbe::denied(false, true),
            MicCapGate::Ready,
        );
        assert_eq!(click.decision, PermissionDecision::RequestPerm);
        assert_eq!(click.notice, Some(PermNoticeKind::Waiting));
        assert_eq!(m.phase, PermPhase::Requesting);
        assert!(m.pending_mic_enable && m.requested_once);

        // Dialog opens and window loses focus -> never judged denied.
        let unfocused = m.tick(
            1_300,
            PermissionProbe::denied(false, false),
            MicCapGate::Ready,
        );
        assert!(unfocused.is_idle());
        assert_eq!(m.phase, PermPhase::Requesting);
        assert!(m.pending_mic_enable);

        // User allows -> auto enable once.
        let granted = m.tick(2_000, PermissionProbe::granted(), MicCapGate::Ready);
        assert_eq!(granted.decision, PermissionDecision::EnableMic);
        assert_eq!(granted.notice, None);
        assert!(granted.dismiss_mic_perm_notice);
        assert_eq!(m.phase, PermPhase::Granted);
        assert!(!m.needs_poll());

        // Further ticks must NOT emit EnableMic again.
        for t in [2_100, 2_500, 10_000] {
            assert!(
                m.tick(t, PermissionProbe::granted(), MicCapGate::Ready)
                    .is_idle()
            );
        }
    }

    #[test]
    fn perm_deny_retryable_consumes_pending_and_never_reloops() {
        let mut m = fresh_machine();
        m.on_enable_click(
            1_000,
            PermissionProbe::denied(false, true),
            MicCapGate::Ready,
        );
        m.tick(
            1_200,
            PermissionProbe::denied(false, false),
            MicCapGate::Ready,
        );

        // Dialog dismissed without "don't ask again": rationale=true.
        let out = m.tick(
            1_600,
            PermissionProbe::denied(true, true),
            MicCapGate::Ready,
        );
        assert_eq!(
            out.decision,
            PermissionDecision::Notice(PermNoticeKind::Retryable)
        );
        assert_eq!(out.notice, Some(PermNoticeKind::Retryable));
        assert!(out.dismiss_mic_perm_notice);
        assert_eq!(m.phase, PermPhase::DeniedRetryable);
        assert!(
            !m.pending_mic_enable,
            "retryable denial must consume pending immediately"
        );
        assert!(m.requested_once);
        assert!(!m.needs_poll());

        // Many subsequent ticks must never RequestPerm or re-emit notice.
        for t in [1_700, 2_000, 5_000, 60_000] {
            assert!(
                m.tick(t, PermissionProbe::denied(true, true), MicCapGate::Ready)
                    .is_idle()
            );
        }

        // User explicitly taps Retry -> allowed to request again because rationale=true.
        let retry = m.on_enable_click(
            61_000,
            PermissionProbe::denied(true, true),
            MicCapGate::Ready,
        );
        assert_eq!(retry.decision, PermissionDecision::RequestPerm);
        assert_eq!(retry.notice, Some(PermNoticeKind::Waiting));
        assert_eq!(m.phase, PermPhase::Requesting);
        assert!(m.pending_mic_enable);
    }

    #[test]
    fn perm_first_request_rationale_false_not_permanent() {
        let mut m = fresh_machine();
        assert!(!m.requested_once);
        // Fresh install: rationale=false BEFORE ever requesting is normal.
        let out = m.on_enable_click(500, PermissionProbe::denied(false, true), MicCapGate::Ready);
        assert_eq!(out.decision, PermissionDecision::RequestPerm);
        assert_eq!(m.phase, PermPhase::Requesting);
        assert!(m.requested_once);

        // Within grace window without observed unfocused, rationale=false does NOT judge yet.
        assert!(
            m.tick(
                1_500,
                PermissionProbe::denied(false, true),
                MicCapGate::Ready
            )
            .is_idle()
        );
        assert_eq!(m.phase, PermPhase::Requesting);
        assert!(m.pending_mic_enable);
    }

    #[test]
    fn perm_dialog_unfocused_not_permanent() {
        let mut m = fresh_machine();
        m.on_enable_click(0, PermissionProbe::denied(false, true), MicCapGate::Ready);
        for t in [100, 500, 1_000, 5_000, 30_000] {
            // Even after >2500ms, unfocused dialog must NEVER be judged denied.
            assert!(
                m.tick(t, PermissionProbe::denied(false, false), MicCapGate::Ready)
                    .is_idle()
            );
            assert_eq!(m.phase, PermPhase::Requesting);
            assert!(m.pending_mic_enable);
        }
    }

    #[test]
    fn perm_permanent_after_observed_dialog_and_no_redialog_on_click_or_tick() {
        let mut m = fresh_machine();
        m.on_enable_click(0, PermissionProbe::denied(false, true), MicCapGate::Ready);
        // Dialog appeared (unfocused), then dismissed with "don't ask again" (rationale=false).
        m.tick(
            200,
            PermissionProbe::denied(false, false),
            MicCapGate::Ready,
        );
        let out = m.tick(600, PermissionProbe::denied(false, true), MicCapGate::Ready);
        assert_eq!(
            out.decision,
            PermissionDecision::Notice(PermNoticeKind::Permanent)
        );
        assert_eq!(out.notice, Some(PermNoticeKind::Permanent));
        assert_eq!(
            perm_notice_action(PermNoticeKind::Permanent),
            PermNoticeAction::OpenSettings
        );
        assert_eq!(m.phase, PermPhase::DeniedPermanent);
        assert!(!m.pending_mic_enable);
        assert!(!m.needs_poll());

        // Clicking enable again never issues RequestPerm and never auto-opens settings.
        for t in [1_000, 2_000, 9_000] {
            let again =
                m.on_enable_click(t, PermissionProbe::denied(false, true), MicCapGate::Ready);
            assert_eq!(
                again.decision,
                PermissionDecision::Notice(PermNoticeKind::Permanent)
            );
            assert_ne!(again.decision, PermissionDecision::RequestPerm);
            assert_ne!(again.decision, PermissionDecision::OpenSettings);
            assert!(
                m.tick(
                    t + 50,
                    PermissionProbe::denied(false, true),
                    MicCapGate::Ready
                )
                .is_idle()
            );
        }
    }

    #[test]
    fn perm_permanent_without_observed_unfocus_waits_2500ms_grace() {
        let mut m = fresh_machine();
        m.on_enable_click(
            1_000,
            PermissionProbe::denied(false, true),
            MicCapGate::Ready,
        );
        // Never unfocused (ROM suppresses dialog for already-denied-permanent): wait grace.
        assert!(
            m.tick(
                1_799,
                PermissionProbe::denied(false, true),
                MicCapGate::Ready
            )
            .is_idle()
        );
        assert!(
            m.tick(
                3_499,
                PermissionProbe::denied(false, true),
                MicCapGate::Ready
            )
            .is_idle()
        );
        assert_eq!(
            m.phase,
            PermPhase::Requesting,
            "before 2500ms still requesting"
        );
        let out = m.tick(
            3_500,
            PermissionProbe::denied(false, true),
            MicCapGate::Ready,
        );
        assert_eq!(out.notice, Some(PermNoticeKind::Permanent));
        assert_eq!(m.phase, PermPhase::DeniedPermanent);
        assert!(!m.pending_mic_enable);
        // No auto-reloop afterwards.
        assert!(
            m.tick(
                10_000,
                PermissionProbe::denied(false, true),
                MicCapGate::Ready
            )
            .is_idle()
        );
    }

    #[test]
    fn perm_settings_return_granted_auto_enables_and_no_repeat() {
        let mut m = fresh_machine();
        // Get into DeniedPermanent first.
        m.on_enable_click(0, PermissionProbe::denied(false, true), MicCapGate::Ready);
        m.tick(
            200,
            PermissionProbe::denied(false, false),
            MicCapGate::Ready,
        );
        m.tick(600, PermissionProbe::denied(false, true), MicCapGate::Ready);
        assert_eq!(m.phase, PermPhase::DeniedPermanent);

        assert_eq!(m.on_settings_clicked(), PermissionDecision::OpenSettings);
        assert!(m.settings_return_pending && m.pending_mic_enable && m.needs_poll());

        // Still on settings page (window unfocused) -> wait quietly.
        assert!(
            m.tick(
                1_000,
                PermissionProbe::denied(false, false),
                MicCapGate::Ready
            )
            .is_idle()
        );
        assert!(m.settings_return_pending && m.pending_mic_enable);

        // Return focused AND granted -> auto EnableMic once, clear all pendings.
        let back = m.tick(2_000, PermissionProbe::granted(), MicCapGate::Ready);
        assert_eq!(back.decision, PermissionDecision::EnableMic);
        assert!(back.dismiss_mic_perm_notice);
        assert_eq!(m.phase, PermPhase::Granted);
        assert!(!m.settings_return_pending && !m.pending_mic_enable);
        assert!(
            m.tick(2_200, PermissionProbe::granted(), MicCapGate::Ready)
                .is_idle()
        );
    }

    #[test]
    fn perm_settings_return_denied_no_loop_and_no_auto_open_settings() {
        let mut m = fresh_machine();
        assert_eq!(m.on_settings_clicked(), PermissionDecision::OpenSettings);
        // Unfocused on settings page -> wait.
        assert!(
            m.tick(
                1_000,
                PermissionProbe::denied(false, false),
                MicCapGate::Ready
            )
            .is_idle()
        );
        // Return focused but still not granted -> single Permanent notice, pendings cleared.
        let back = m.tick(
            2_000,
            PermissionProbe::denied(false, true),
            MicCapGate::Ready,
        );
        assert_eq!(
            back.decision,
            PermissionDecision::Notice(PermNoticeKind::Permanent)
        );
        assert_eq!(back.notice, Some(PermNoticeKind::Permanent));
        assert_eq!(m.phase, PermPhase::DeniedPermanent);
        assert!(!m.settings_return_pending && !m.pending_mic_enable);
        // Subsequent ticks never emit OpenSettings or another notice loop.
        for t in [2_200, 3_000, 30_000] {
            assert!(
                m.tick(t, PermissionProbe::denied(false, true), MicCapGate::Ready)
                    .is_idle()
            );
        }
    }

    #[test]
    fn perm_denied_retryable_after_settings_or_other_flags_reset_semantics() {
        // requested_once=true from earlier denial, but rationale=true now (user re-enabled rationale
        // or ROM restored rationale) must allow re-request rather than permanent.
        let mut m = PermissionMachine {
            requested_once: true,
            ..PermissionMachine::new()
        };
        let out = m.on_enable_click(100, PermissionProbe::denied(true, true), MicCapGate::Ready);
        assert_eq!(out.decision, PermissionDecision::RequestPerm);

        // requested_once=true with rationale=false and focused -> permanent without RequestPerm.
        let mut m2 = PermissionMachine {
            requested_once: true,
            ..PermissionMachine::new()
        };
        let out2 = m2.on_enable_click(100, PermissionProbe::denied(false, true), MicCapGate::Ready);
        assert_eq!(
            out2.decision,
            PermissionDecision::Notice(PermNoticeKind::Permanent)
        );
        assert_eq!(m2.phase, PermPhase::DeniedPermanent);
    }

    #[test]
    fn wait_negotiation_pends_and_auto_requests_when_gate_ready() {
        let mut m = fresh_machine();
        // Probe rationale=false before first request; gate is still negotiating.
        let out = m.on_enable_click(
            1_000,
            PermissionProbe::denied(false, true),
            MicCapGate::WaitNegotiation,
        );
        assert_eq!(out.notice, Some(PermNoticeKind::Waiting));
        assert_ne!(out.decision, PermissionDecision::RequestPerm);
        assert!(m.pending_mic_enable && m.waiting_on_gate);
        assert!(!m.requested_once, "not requested Android perm yet");

        // Still negotiating: quiet waiting ticks, keeps pending.
        assert!(
            m.tick(
                5_000,
                PermissionProbe::denied(false, true),
                MicCapGate::WaitNegotiation
            )
            .is_idle()
        );
        assert!(m.pending_mic_enable);

        // Gate becomes Ready -> automatically continues permission flow (RequestPerm).
        let go = m.tick(
            6_000,
            PermissionProbe::denied(false, true),
            MicCapGate::Ready,
        );
        assert_eq!(go.decision, PermissionDecision::RequestPerm);
        assert_eq!(go.notice, Some(PermNoticeKind::Waiting));
        assert_eq!(m.phase, PermPhase::Requesting);
        assert!(!m.waiting_on_gate);
        assert_eq!(m.request_started_ms, 6_000);
        assert!(m.pending_mic_enable);

        // User allows -> auto enables without another click.
        assert_eq!(
            m.tick(7_000, PermissionProbe::granted(), MicCapGate::Ready)
                .decision,
            PermissionDecision::EnableMic
        );
    }

    #[test]
    fn wait_negotiation_already_granted_android_perm_enables_once_ready() {
        let mut m = fresh_machine();
        m.on_enable_click(0, PermissionProbe::granted(), MicCapGate::WaitNegotiation);
        assert_eq!(
            m.phase,
            PermPhase::NotAsked,
            "does not enable before gate Ready even if Android granted"
        );
        let out = m.tick(500, PermissionProbe::granted(), MicCapGate::Ready);
        assert_eq!(out.decision, PermissionDecision::EnableMic);
        assert!(!m.pending_mic_enable && !m.waiting_on_gate);
        assert!(
            m.tick(700, PermissionProbe::granted(), MicCapGate::Ready)
                .is_idle()
        );
    }

    #[test]
    fn wait_negotiation_10s_timeout_clears_pending_and_never_dead_waits() {
        let mut m = fresh_machine();
        m.on_enable_click(
            2_000,
            PermissionProbe::denied(false, true),
            MicCapGate::WaitNegotiation,
        );
        // Just before 10s (10_000 + 2_000 = 12_000): still pending.
        assert!(
            m.tick(
                11_999,
                PermissionProbe::denied(false, true),
                MicCapGate::WaitNegotiation
            )
            .is_idle()
        );
        assert!(m.pending_mic_enable && m.waiting_on_gate);

        let timeout = m.tick(
            12_000,
            PermissionProbe::denied(false, true),
            MicCapGate::WaitNegotiation,
        );
        assert_eq!(
            timeout.decision,
            PermissionDecision::Notice(PermNoticeKind::Timeout)
        );
        assert_eq!(timeout.notice, Some(PermNoticeKind::Timeout));
        assert_eq!(
            perm_notice_level(PermNoticeKind::Timeout),
            NoticeLevel::Warning
        );
        assert!(!m.pending_mic_enable && !m.waiting_on_gate);
        assert!(!m.needs_poll());

        // After timeout, even if gate later becomes Ready on passive ticks, nothing fires.
        assert!(
            m.tick(13_000, PermissionProbe::granted(), MicCapGate::Ready)
                .is_idle()
        );
    }

    #[test]
    fn wait_negotiation_turns_blocked_or_unsupported_clears_pending_without_request() {
        let mut m = fresh_machine();
        m.on_enable_click(
            0,
            PermissionProbe::denied(false, true),
            MicCapGate::WaitNegotiation,
        );
        let out = m.tick(
            1_000,
            PermissionProbe::denied(false, true),
            MicCapGate::BlockedNoPermission,
        );
        assert_eq!(out.notice, Some(PermNoticeKind::NoCapPermission));
        assert!(!m.pending_mic_enable);

        m.on_enable_click(
            2_000,
            PermissionProbe::denied(false, true),
            MicCapGate::WaitNegotiation,
        );
        let out2 = m.tick(
            3_000,
            PermissionProbe::denied(false, true),
            MicCapGate::UnsupportedByHost,
        );
        assert_eq!(out2.notice, Some(PermNoticeKind::Unsupported));
        assert!(!m.pending_mic_enable);

        // Even with Android permission granted, host declaring unsupported while waiting never EnableMic.
        m.on_enable_click(
            4_000,
            PermissionProbe::granted(),
            MicCapGate::WaitNegotiation,
        );
        let out3 = m.tick(
            4_500,
            PermissionProbe::granted(),
            MicCapGate::UnsupportedByHost,
        );
        assert_ne!(out3.decision, PermissionDecision::EnableMic);
        assert_eq!(out3.notice, Some(PermNoticeKind::Unsupported));
    }

    #[test]
    fn reset_clears_pending_preserves_requested_once_and_permanent_phase() {
        let mut m = fresh_machine();
        m.on_enable_click(
            1_000,
            PermissionProbe::denied(false, true),
            MicCapGate::Ready,
        );
        assert!(m.needs_poll());
        m.reset();
        assert_eq!(m.phase, PermPhase::NotAsked);
        assert!(!m.pending_mic_enable && !m.settings_return_pending && !m.waiting_on_gate);
        assert!(
            m.requested_once,
            "requested_once persists across session reset"
        );
        assert!(
            m.tick(1_100, PermissionProbe::granted(), MicCapGate::Ready)
                .is_idle()
        );

        // Permanent phase also survives reset.
        let mut p = fresh_machine();
        p.on_enable_click(0, PermissionProbe::denied(false, true), MicCapGate::Ready);
        p.tick(
            100,
            PermissionProbe::denied(false, false),
            MicCapGate::Ready,
        );
        p.tick(400, PermissionProbe::denied(false, true), MicCapGate::Ready);
        assert_eq!(p.phase, PermPhase::DeniedPermanent);
        p.settings_return_pending = true;
        p.pending_mic_enable = true;
        p.reset();
        assert_eq!(p.phase, PermPhase::DeniedPermanent);
        assert!(!p.needs_poll());
        assert_eq!(
            p.on_enable_click(
                5_000,
                PermissionProbe::denied(false, true),
                MicCapGate::Ready
            )
            .notice,
            Some(PermNoticeKind::Permanent)
        );
    }

    #[test]
    fn tick_without_intent_syncs_granted_without_auto_enabling_and_double_click_guard() {
        let mut m = fresh_machine();
        m.on_enable_click(0, PermissionProbe::denied(false, true), MicCapGate::Ready);
        // Double click while dialog in flight does NOT re-emit RequestPerm.
        let second =
            m.on_enable_click(300, PermissionProbe::denied(false, true), MicCapGate::Ready);
        assert!(
            second.is_idle(),
            "in-flight request ignores duplicate click"
        );

        // User cancels pending intent (e.g. tapped pending badge): dialog result granted later
        // updates phase to Granted but does NOT auto-enable.
        let cancelled = m.cancel_pending();
        assert!(cancelled.dismiss_mic_perm_notice);
        assert!(!m.pending_mic_enable);
        // Still Requesting phase so dialog dismissal is observed, then settles.
        let settled = m.tick(2_000, PermissionProbe::granted(), MicCapGate::Ready);
        assert_eq!(settled.decision, PermissionDecision::None);
        assert_eq!(m.phase, PermPhase::Granted);
        assert!(!m.needs_poll());

        // Passive sync helper never emits EnableMic.
        let mut p = fresh_machine();
        assert!(p.sync_passive_grant(PermissionProbe::granted()));
        assert_eq!(p.phase, PermPhase::Granted);
        assert!(!p.sync_passive_grant(PermissionProbe::granted()));
    }

    #[test]
    fn outcome_invariant_holds_for_notice_decisions() {
        let m = PermissionMachine::new();
        let _ = m;
        for kind in [
            PermNoticeKind::Waiting,
            PermNoticeKind::Retryable,
            PermNoticeKind::Permanent,
            PermNoticeKind::Unsupported,
            PermNoticeKind::NoCapPermission,
            PermNoticeKind::Timeout,
        ] {
            let o = PermissionOutcome::notice_only(kind);
            assert_eq!(o.decision, PermissionDecision::Notice(kind));
            assert_eq!(o.notice, Some(kind));
            assert!(o.dismiss_mic_perm_notice);
        }
    }
}
