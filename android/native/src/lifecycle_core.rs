//! Pure-`std` session control lifecycle and restoration gates (`W-11`).
//!
//! Verified against `client-core` (`handle/input.rs`, `handle/preferences.rs`,
//! `handle/handshake.rs`) — `client-core` itself is NOT modified:
//! - `handle.restore_input_control()` doc: "Called only by a focused viewer
//!   after its first frame and outside local menus/transitions. One attempt per
//!   restored connection, not a retry loop." Internally it is a no-op unless
//!   `transport_recovering()` or `restore_input_pending && control_enabled`;
//!   when `ensure_ready` fails it returns early WITHOUT clearing pending, and
//!   when `annotation.enabled || annotation.toggling()` it CLEARS pending and
//!   disables mouse — so the caller must never invoke it while annotating or
//!   before ready/transport_connected/first-frame/focus!
//! - `handle.suspend_mouse_control()` passes `user_choice = false` in
//!   `change_mouse_mode(View, false, false)`: it does NOT touch in-memory
//!   `device_preferences.control_enabled`/`mouse_mode` and does NOT call
//!   `publish_device_preferences`. Contrast with `handle.set_mouse_mode(View)`
//!   (what `ControlChannel::release()` calls) which passes `user_choice = true`
//!   and flips `control_enabled = false`, breaking later auto-restore.
//! - Android has no subscriber to `handle.device_preference_updates()` and never
//!   calls `restore_device_preferences`, so `user_choice=true` only mutates
//!   per-handle in-memory state and never writes Android `prefs.rs` to disk.
//!   Session-local give-back still prefers `suspend_mouse_control()` so
//!   `control_enabled` intent is preserved inside the session.

#![allow(dead_code)]

/// Constant invariant: `ControllerApp::Drop` must never overwrite persisted
/// preferences with transient shutdown state.
pub const DROP_SAVES_PREFERENCES: bool = false;

/// Ordered steps for session-local "交还控制".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleaseStep {
    /// Call `ControlChannel::release_remote_inputs(&[])` first while the turn is
    /// still held so held buttons/keys/touches release on the wire.
    ReleaseRemoteInputs,
    /// Then call `StreamControlHandle::suspend_mouse_control()` (NOT
    /// `set_mouse_mode(MouseMode::View)` and NOT `ControlChannel::release()`).
    SuspendMouseControl,
}

pub const fn release_control_steps() -> [ReleaseStep; 2] {
    [
        ReleaseStep::ReleaseRemoteInputs,
        ReleaseStep::SuspendMouseControl,
    ]
}

/// Pure mirror of `ControlChannel::take()`'s preconditions: `granted()` is true
/// when permissions have not arrived yet (`granted_opt == None`), and `ready()`.
pub fn take_preconditions_ok(granted_opt: Option<bool>, ready: bool) -> bool {
    granted_opt.unwrap_or(true) && ready
}

/// Plan which handle method a session-local "申请控制" button should invoke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestStrategy {
    /// `ControlChannel::take()` (sets `MouseMode::Local` absolute pointer, matching
    /// Android gesture coordinate model, and confirms neutral cursor).
    TakeLocal,
    /// `StreamControlHandle::ask_control()` when user explicitly asks the host's
    /// user/participant for the token via host prompt flow.
    AskControl,
    /// Cannot request yet (no CONTROL capability granted by host policy).
    DenyByCapability,
}

pub fn plan_request_strategy(
    granted_opt: Option<bool>,
    via_explicit_host_prompt: bool,
) -> RequestStrategy {
    if granted_opt == Some(false) {
        return RequestStrategy::DenyByCapability;
    }
    if via_explicit_host_prompt {
        RequestStrategy::AskControl
    } else {
        RequestStrategy::TakeLocal
    }
}

/// All gates for calling `restore_input_control()` once. Mirrors and extends the
/// upstream doc contract with Android UI states (sheet, clipboard card, IME).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RestoreGate {
    pub session_active: bool,
    pub transport_connected: bool,
    pub session_ready: bool,
    pub first_frame_presented: bool,
    pub window_focused: bool,
    pub menu_open: bool,
    pub annotation_open_or_toggling: bool,
    pub sheet_open: bool,
    pub clipboard_card_blocks_input: bool,
    pub ime_transitioning: bool,
}

impl RestoreGate {
    pub fn all_open(&self) -> bool {
        self.session_active
            && self.transport_connected
            && self.session_ready
            && self.first_frame_presented
            && self.window_focused
            && !self.menu_open
            && !self.annotation_open_or_toggling
            && !self.sheet_open
            && !self.clipboard_card_blocks_input
            && !self.ime_transitioning
    }
}

/// One-attempt-per-connection-epoch tracker around `restore_input_control`.
#[derive(Debug, Default)]
pub struct RestoreEpochGate {
    epoch: u64,
    attempted_epoch: Option<u64>,
}

impl RestoreEpochGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Call when a new session/transport connection epoch starts (new handle or
    /// reconnect where shared `restore_input_pending` is armed again).
    pub fn on_connection_epoch_reset(&mut self) {
        self.epoch = self.epoch.saturating_add(1);
        self.attempted_epoch = None;
    }

    pub fn clear(&mut self) {
        self.attempted_epoch = None;
        self.epoch = 0;
    }

    /// Returns `true` at most ONCE per epoch when all gates are open. Consumes the
    /// epoch attempt immediately (caller must call `handle.restore_input_control()`
    /// on that exact `true` and never in a polling loop).
    pub fn should_attempt(&mut self, gate: &RestoreGate) -> bool {
        if !gate.all_open() {
            return false;
        }
        if self.attempted_epoch == Some(self.epoch) {
            return false;
        }
        self.attempted_epoch = Some(self.epoch);
        true
    }
}

/// Four resident control capsule states (`Layout.capsules`, independent of HUD
/// 4s auto-hide or `remote_notice` 3s timeout).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapsuleKind {
    /// 控制中（本端持有控制权）— tap to give back (suspend).
    Controlling,
    /// 仅观看（可点击申请）— tap to take/request.
    ViewOnly,
    /// 取权中（已请求令牌等待应答）— shows pending state.
    Requesting,
    /// 不可用 / 被拒绝（原因 + 重试）。
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapsuleTapAction {
    None,
    SuspendControl,
    RequestControl,
    RetryRequest,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapsuleView {
    pub kind: CapsuleKind,
    pub tap: CapsuleTapAction,
    /// ASCII reason code for structured logic/tests (never translated strings).
    pub reason_code: Option<&'static str>,
    /// Optional free-form holder/refusal detail (e.g. who holds the token); not
    /// used for branching logic.
    pub detail: Option<String>,
}

pub struct CapsuleInput<'a> {
    pub session_active: bool,
    pub transport_connected: bool,
    /// `snapshot.mouse_mode == MouseMode::View` (true means mouse mode is View).
    pub mouse_mode_view: bool,
    pub holds_turn: bool,
    /// `handle.granted()` mapped to `None` (unknown) or `Some(contains(CONTROL))`.
    pub control_granted: Option<bool>,
    pub refusal_message: Option<&'a str>,
    pub held_by_detail: Option<&'a str>,
}

pub fn classify_capsule(input: &CapsuleInput<'_>) -> CapsuleView {
    if !input.session_active || !input.transport_connected {
        return CapsuleView {
            kind: CapsuleKind::Unavailable,
            tap: CapsuleTapAction::None,
            reason_code: Some("disconnected"),
            detail: None,
        };
    }
    if input.control_granted == Some(false) {
        return CapsuleView {
            kind: CapsuleKind::Unavailable,
            tap: CapsuleTapAction::None,
            reason_code: Some("capability_denied"),
            detail: None,
        };
    }
    if !input.mouse_mode_view {
        if input.holds_turn {
            return CapsuleView {
                kind: CapsuleKind::Controlling,
                tap: CapsuleTapAction::SuspendControl,
                reason_code: None,
                detail: None,
            };
        }
        return CapsuleView {
            kind: CapsuleKind::Requesting,
            tap: CapsuleTapAction::None,
            reason_code: Some("asking_token"),
            detail: input.held_by_detail.map(str::to_owned),
        };
    }
    if let Some(msg) = input.refusal_message {
        if !msg.trim().is_empty() {
            return CapsuleView {
                kind: CapsuleKind::Unavailable,
                tap: CapsuleTapAction::RetryRequest,
                reason_code: Some("refused"),
                detail: Some(msg.to_owned()),
            };
        }
    }
    CapsuleView {
        kind: CapsuleKind::ViewOnly,
        tap: CapsuleTapAction::RequestControl,
        reason_code: None,
        detail: input.held_by_detail.map(str::to_owned),
    }
}

/// Resident capsule visibility: visible on Viewer whenever there is a session,
/// never tied to HUD visibility (`hud_visible` intentionally ignored).
pub fn capsule_should_show(
    screen_is_viewer: bool,
    session_active: bool,
    _hud_visible: bool,
) -> bool {
    screen_is_viewer && session_active
}

/// Persistent refusal reason latch: survives HUD auto-hide and notice TTL expiry,
/// cleared only when control is gained, user cancels/leaves session, or a new
/// session generation starts (or an explicit ViewOnly state with no refusal).
#[derive(Debug, Default)]
pub struct RefusalLatch {
    session_gen: u64,
    reason_code: Option<&'static str>,
    detail: Option<String>,
}

impl RefusalLatch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sync(&mut self, session_gen: u64, view: &CapsuleView) {
        if self.session_gen != session_gen {
            self.session_gen = session_gen;
            self.reason_code = None;
            self.detail = None;
        }
        match view.kind {
            CapsuleKind::Unavailable | CapsuleKind::Requesting => {
                if view.reason_code.is_some() {
                    self.reason_code = view.reason_code;
                    self.detail = view.detail.clone();
                }
            }
            CapsuleKind::Controlling | CapsuleKind::ViewOnly => {
                // Granted (or cleanly watching with no refusal) clears latch.
                self.reason_code = None;
                self.detail = None;
            }
        }
    }

    pub fn clear(&mut self) {
        self.reason_code = None;
        self.detail = None;
    }

    pub fn reason(&self) -> Option<(&'static str, Option<&str>)> {
        self.reason_code.map(|c| (c, self.detail.as_deref()))
    }
}

/// Pure display orientation lock decision: Viewer-only session override, restored
/// to fullUser (13) outside Viewer. Uses `intent::requested_orientation` in caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerOrientationChoice {
    FollowSystem,
    Landscape,
    Portrait,
}

impl Default for ViewerOrientationChoice {
    fn default() -> Self {
        Self::FollowSystem
    }
}

pub fn session_orientation_lock(choice: ViewerOrientationChoice, screen_is_viewer: bool) -> i32 {
    if !screen_is_viewer {
        return 13; // SCREEN_ORIENTATION_FULL_USER
    }
    match choice {
        ViewerOrientationChoice::FollowSystem => 13,
        ViewerOrientationChoice::Landscape => 0, // SCREEN_ORIENTATION_LANDSCAPE (or userLandscape=11)
        ViewerOrientationChoice::Portrait => 1,  // SCREEN_ORIENTATION_PORTRAIT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_gate() -> RestoreGate {
        RestoreGate {
            session_active: true,
            transport_connected: true,
            session_ready: true,
            first_frame_presented: true,
            window_focused: true,
            menu_open: false,
            annotation_open_or_toggling: false,
            sheet_open: false,
            clipboard_card_blocks_input: false,
            ime_transitioning: false,
        }
    }

    #[test]
    fn drop_never_persists_preferences_and_release_order_is_locked() {
        assert!(!DROP_SAVES_PREFERENCES);
        assert_eq!(
            release_control_steps(),
            [
                ReleaseStep::ReleaseRemoteInputs,
                ReleaseStep::SuspendMouseControl
            ]
        );
    }

    #[test]
    fn take_preconditions_match_control_channel_granted_semantics() {
        assert!(take_preconditions_ok(None, true)); // permissions unknown -> optimistic
        assert!(take_preconditions_ok(Some(true), true));
        assert!(!take_preconditions_ok(Some(false), true));
        assert!(!take_preconditions_ok(None, false)); // not ready
        assert_eq!(
            plan_request_strategy(Some(false), false),
            RequestStrategy::DenyByCapability
        );
        assert_eq!(
            plan_request_strategy(None, false),
            RequestStrategy::TakeLocal
        );
        assert_eq!(
            plan_request_strategy(Some(true), true),
            RequestStrategy::AskControl
        );
    }

    #[test]
    fn restore_epoch_attempts_once_and_never_loops() {
        let mut tracker = RestoreEpochGate::new();
        let gate = open_gate();
        assert!(tracker.should_attempt(&gate));
        for _ in 0..500 {
            assert!(
                !tracker.should_attempt(&gate),
                "must never loop in same epoch"
            );
        }
        tracker.on_connection_epoch_reset();
        assert!(tracker.should_attempt(&gate));
        assert!(!tracker.should_attempt(&gate));
    }

    #[test]
    fn restore_blocked_gates_do_not_consume_attempt() {
        // Exercise every single blocking condition.
        macro_rules! check_field {
            ($field:ident, $bad:expr) => {{
                let mut t = RestoreEpochGate::new();
                let mut g = open_gate();
                g.$field = $bad;
                assert!(
                    !t.should_attempt(&g),
                    concat!("should block on ", stringify!($field))
                );
                let ok = open_gate();
                assert!(
                    t.should_attempt(&ok),
                    concat!("should still attempt after clearing ", stringify!($field))
                );
            }};
        }
        check_field!(session_active, false);
        check_field!(transport_connected, false);
        check_field!(session_ready, false);
        check_field!(first_frame_presented, false);
        check_field!(window_focused, false);
        check_field!(menu_open, true);
        check_field!(annotation_open_or_toggling, true);
        check_field!(sheet_open, true);
        check_field!(clipboard_card_blocks_input, true);
        check_field!(ime_transitioning, true);
    }

    #[test]
    fn capsule_four_states_and_actions() {
        let base = CapsuleInput {
            session_active: true,
            transport_connected: true,
            mouse_mode_view: true,
            holds_turn: false,
            control_granted: Some(true),
            refusal_message: None,
            held_by_detail: None,
        };
        assert_eq!(classify_capsule(&base).kind, CapsuleKind::ViewOnly);
        assert_eq!(
            classify_capsule(&base).tap,
            CapsuleTapAction::RequestControl
        );

        let holding = CapsuleInput {
            mouse_mode_view: false,
            holds_turn: true,
            ..base
        };
        assert_eq!(classify_capsule(&holding).kind, CapsuleKind::Controlling);
        assert_eq!(
            classify_capsule(&holding).tap,
            CapsuleTapAction::SuspendControl
        );

        let asking = CapsuleInput {
            mouse_mode_view: false,
            holds_turn: false,
            ..base
        };
        assert_eq!(classify_capsule(&asking).kind, CapsuleKind::Requesting);

        let refused = CapsuleInput {
            refusal_message: Some("host refused"),
            ..base
        };
        let v = classify_capsule(&refused);
        assert_eq!(v.kind, CapsuleKind::Unavailable);
        assert_eq!(v.tap, CapsuleTapAction::RetryRequest);
        assert_eq!(v.reason_code, Some("refused"));

        let denied = CapsuleInput {
            control_granted: Some(false),
            ..base
        };
        assert_eq!(
            classify_capsule(&denied).reason_code,
            Some("capability_denied")
        );
        assert_eq!(classify_capsule(&denied).tap, CapsuleTapAction::None);

        let offline = CapsuleInput {
            transport_connected: false,
            ..base
        };
        assert_eq!(classify_capsule(&offline).kind, CapsuleKind::Unavailable);
        assert_eq!(classify_capsule(&offline).reason_code, Some("disconnected"));
    }

    #[test]
    fn capsule_visibility_and_refusal_latch_ignore_hud_and_notice_timeouts() {
        assert!(capsule_should_show(true, true, false)); // HUD hidden -> capsule STILL visible!
        assert!(capsule_should_show(true, true, true));
        assert!(!capsule_should_show(false, true, true));
        assert!(!capsule_should_show(true, false, true));

        let mut latch = RefusalLatch::new();
        let refused = CapsuleView {
            kind: CapsuleKind::Unavailable,
            tap: CapsuleTapAction::RetryRequest,
            reason_code: Some("refused"),
            detail: Some("held by Bob".into()),
        };
        latch.sync(1, &refused);
        assert_eq!(latch.reason(), Some(("refused", Some("held by Bob"))));
        // Simulate 4s HUD hide and 3s notice expiry passing: latch.sync only reads
        // capsule state, so repeated syncs without reason_code do not clear? Keep
        // last refusal on Requesting transient without wiping.
        for _ in 0..300 {
            latch.sync(1, &refused);
        }
        assert!(latch.reason().is_some());

        // Session change clears latch.
        let viewing = CapsuleView {
            kind: CapsuleKind::ViewOnly,
            tap: CapsuleTapAction::RequestControl,
            reason_code: None,
            detail: None,
        };
        latch.sync(2, &viewing);
        assert_eq!(latch.reason(), None);

        // New refusal on gen 2, then control gained -> clears immediately.
        latch.sync(2, &refused);
        assert!(latch.reason().is_some());
        let granted = CapsuleView {
            kind: CapsuleKind::Controlling,
            tap: CapsuleTapAction::SuspendControl,
            reason_code: None,
            detail: None,
        };
        latch.sync(2, &granted);
        assert_eq!(latch.reason(), None);
        latch.sync(2, &refused);
        latch.clear();
        assert_eq!(latch.reason(), None);
    }

    #[test]
    fn viewer_orientation_restores_full_user_outside_viewer() {
        assert_eq!(
            session_orientation_lock(ViewerOrientationChoice::Landscape, true),
            0
        );
        assert_eq!(
            session_orientation_lock(ViewerOrientationChoice::Portrait, true),
            1
        );
        assert_eq!(
            session_orientation_lock(ViewerOrientationChoice::FollowSystem, true),
            13
        );
        assert_eq!(
            session_orientation_lock(ViewerOrientationChoice::Landscape, false),
            13
        );
        assert_eq!(
            session_orientation_lock(ViewerOrientationChoice::Portrait, false),
            13
        );
    }
}
