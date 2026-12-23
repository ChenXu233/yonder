//! W-12 cross-module integration tests: notices queue/UI wiring, microphone
//! capability + permission state machine, storage return, prefs warning,
//! clipboard Expanded/Capsule + Back/X semantics, device list empty states and
//! refresh slot stability, detail_row touch expansion.

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Event, PointerButton, Pos2, Rect, Shape, Vec2, pos2, vec2};

use crate::back::{BackAction, BackState, compute_back};
use crate::notices::{
    ClipboardCardMode, NoticeAction, NoticeCode, NoticeLevel, TextLang, default_ttl, notice_text,
};
use crate::perm_bridge::{StorageReturnEvent, StorageReturnInput, storage_return_step};
use crate::permission::{
    MicCapGate, NEGOTIATION_TIMEOUT_MS, NO_DIALOG_PERMANENT_TIMEOUT_MS, PermPhase, PermissionProbe,
};
use crate::session_actions::{
    clipboard_back_transition_pure, clipboard_blocks_input_pure, notice_action_label,
    notice_action_to_ui, ui_action_to_notice,
};
use crate::ui::devices::{self, DeviceRow};
use crate::ui::notices_ui as nu;
use crate::ui::notices_ui::{
    ClipboardUiEvent, NoticeUiEvent, UiNoticeAction, UiNoticeItem, UiNoticeLevel,
};
use crate::ui::{controls, theme};
use crate::{ControllerApp, Screen};

fn make_app() -> ControllerApp {
    let mut app = ControllerApp::load(None);
    app.pending_link = None;
    app
}

// ---------------------------------------------------------------------------
// 1. Microphone capability gate & permission state machine
// ---------------------------------------------------------------------------

#[test]
fn mic_capability_gate_blocks_before_os_permission_even_when_os_granted() {
    for (gate, code) in [
        (MicCapGate::UnsupportedByHost, NoticeCode::MicCapUnsupported),
        (MicCapGate::BlockedNoPermission, NoticeCode::MicNoPermission),
    ] {
        for probe in [
            PermissionProbe::denied(false, true),
            PermissionProbe::granted(),
        ] {
            let mut app = make_app();
            app.start_mic_enable_with(1_000, probe, gate);
            assert_eq!(
                app.mic_perm_requests, 0,
                "never request OS permission for {gate:?}"
            );
            assert_eq!(
                app.mic_enable_dispatches, 0,
                "never enable mic for {gate:?}"
            );
            assert!(!app.mic_perm.needs_poll());
            let n = app.notices.get_key("mic-perm").expect("cap notice shown");
            assert_eq!(n.code, code);
            assert_eq!(
                n.level,
                NoticeLevel::Warning,
                "cap denial uses Warning not Error"
            );
            assert!(!n.persistent);
            assert_eq!(n.action, None);
        }
    }
}

#[test]
fn mic_granted_ready_enables_directly_without_prompt() {
    let mut app = make_app();
    app.start_mic_enable_with(1_000, PermissionProbe::granted(), MicCapGate::Ready);
    assert_eq!(app.mic_enable_dispatches, 1);
    assert_eq!(app.mic_perm_requests, 0);
    assert!(app.notices.get_key("mic-perm").is_none());
    assert!(!app.mic_perm.needs_poll());
    assert_eq!(app.mic_perm.phase, PermPhase::Granted);
}

#[test]
fn mic_retryable_denial_is_amber_and_only_explicit_retry_reprompts() {
    let mut app = make_app();
    app.start_mic_enable_with(
        1_000,
        PermissionProbe::denied(false, true),
        MicCapGate::Ready,
    );
    assert_eq!(
        app.mic_perm_requests, 1,
        "first click requests OS permission"
    );
    assert_eq!(app.mic_perm.phase, PermPhase::Requesting);
    assert!(app.mic_perm.needs_poll());
    let waiting = app.notices.get_key("mic-perm").expect("waiting notice");
    assert_eq!(waiting.code, NoticeCode::MicPermWaiting);
    assert_eq!(waiting.level, NoticeLevel::Info);
    assert!(waiting.persistent);

    // Dialog holds focus (window unfocused): must not judge denial.
    app.tick_mic_permission_with(
        1_100,
        PermissionProbe::denied(true, false),
        MicCapGate::Ready,
    );
    assert_eq!(app.mic_perm.phase, PermPhase::Requesting);
    assert_eq!(app.mic_perm_requests, 1);

    // Dialog closes with rationale=true -> DeniedRetryable amber notice, pending cleared.
    app.tick_mic_permission_with(
        1_300,
        PermissionProbe::denied(true, true),
        MicCapGate::Ready,
    );
    assert_eq!(app.mic_perm.phase, PermPhase::DeniedRetryable);
    assert!(!app.mic_perm.pending_mic_enable);
    assert!(!app.mic_perm.needs_poll());
    let n = app.notices.get_key("mic-perm").expect("retryable notice");
    assert_eq!(n.code, NoticeCode::MicPermRetryable);
    assert_eq!(n.level, NoticeLevel::Warning);
    assert_ne!(n.level, NoticeLevel::Error);
    assert!(!n.persistent);
    assert_eq!(n.action, Some(NoticeAction::RetryMicPermission));

    for t in [1_400, 1_600, 2_000] {
        app.tick_mic_permission_with(t, PermissionProbe::denied(true, true), MicCapGate::Ready);
    }
    assert_eq!(app.mic_perm_requests, 1, "ticks never auto-reprompt");

    // Explicit retry click requests again.
    app.start_mic_enable_with(
        3_000,
        PermissionProbe::denied(true, true),
        MicCapGate::Ready,
    );
    assert_eq!(app.mic_perm_requests, 2);
    assert_eq!(app.mic_perm.phase, PermPhase::Requesting);
    app.mic_perm.reset();
}

#[test]
fn mic_permanent_denial_open_settings_return_auto_enables_once_or_reports_once() {
    // Path 1: dialog observed unfocused then returns focused rationale=false.
    let mut app = make_app();
    app.start_mic_enable_with(
        1_000,
        PermissionProbe::denied(false, true),
        MicCapGate::Ready,
    );
    assert_eq!(app.mic_perm_requests, 1);
    app.tick_mic_permission_with(
        1_100,
        PermissionProbe::denied(false, false),
        MicCapGate::Ready,
    );
    assert_eq!(app.mic_perm.phase, PermPhase::Requesting);
    app.tick_mic_permission_with(
        1_200,
        PermissionProbe::denied(false, true),
        MicCapGate::Ready,
    );
    assert_eq!(app.mic_perm.phase, PermPhase::DeniedPermanent);
    assert!(!app.mic_perm.needs_poll());
    let n = app.notices.get_key("mic-perm").expect("permanent notice");
    assert_eq!(n.code, NoticeCode::MicPermPermanent);
    assert_eq!(n.level, NoticeLevel::Warning);
    assert_eq!(n.action, Some(NoticeAction::OpenSettings));
    assert_eq!(
        notice_action_label(n.action.unwrap(), TextLang::Zh),
        "去系统设置"
    );

    // Click the notice's OpenSettings action through the UI event pipeline.
    let id = n.id;
    app.handle_notice_ui_events(vec![NoticeUiEvent::RunAction(
        id,
        UiNoticeAction::OpenSettings,
    )]);
    assert!(app.mic_perm.settings_return_pending);
    assert!(app.mic_perm.pending_mic_enable);
    assert!(app.mic_perm.needs_poll());
    assert_eq!(
        app.mic_perm_requests, 1,
        "OpenSettings never re-requests OS dialog"
    );

    // Still on settings activity (unfocused): stays pending quietly.
    app.tick_mic_permission_with(
        1_300,
        PermissionProbe::denied(false, false),
        MicCapGate::Ready,
    );
    assert!(app.mic_perm.settings_return_pending);
    assert_eq!(app.mic_enable_dispatches, 0);

    // Returns from settings with grant: auto EnableMic exactly once.
    app.tick_mic_permission_with(1_400, PermissionProbe::granted(), MicCapGate::Ready);
    assert_eq!(app.mic_enable_dispatches, 1);
    assert!(!app.mic_perm.settings_return_pending);
    assert!(!app.mic_perm.pending_mic_enable);
    assert!(!app.mic_perm.needs_poll());
    assert!(app.notices.get_key("mic-perm").is_none());
    for t in [1_500, 1_800, 2_200] {
        app.tick_mic_permission_with(t, PermissionProbe::granted(), MicCapGate::Ready);
    }
    assert_eq!(app.mic_enable_dispatches, 1, "never re-enables repeatedly");

    // Second round-trip returning WITHOUT grant: one Permanent notice, no auto settings/dialog.
    app.mic_perm.phase = PermPhase::DeniedPermanent;
    app.execute_notice_action(NoticeAction::OpenSettings);
    assert!(app.mic_perm.settings_return_pending && app.mic_perm.needs_poll());
    let req_before = app.mic_perm_requests;
    app.tick_mic_permission_with(
        3_000,
        PermissionProbe::denied(false, true),
        MicCapGate::Ready,
    );
    assert_eq!(
        app.mic_perm_requests, req_before,
        "no OS prompt on settings return"
    );
    assert!(!app.mic_perm.needs_poll());
    assert!(!app.mic_perm.settings_return_pending);
    let n2 = app
        .notices
        .get_key("mic-perm")
        .expect("still denied notice");
    assert_eq!(n2.code, NoticeCode::MicPermPermanent);
    assert_eq!(n2.level, NoticeLevel::Warning);
    assert_eq!(n2.action, Some(NoticeAction::OpenSettings));

    // Path 2: ROM suppresses dialog (never unfocused, rationale=false) -> Permanent after grace.
    let mut app2 = make_app();
    app2.start_mic_enable_with(
        5_000,
        PermissionProbe::denied(false, true),
        MicCapGate::Ready,
    );
    app2.tick_mic_permission_with(
        5_000 + NO_DIALOG_PERMANENT_TIMEOUT_MS - 100,
        PermissionProbe::denied(false, true),
        MicCapGate::Ready,
    );
    assert_eq!(
        app2.mic_perm.phase,
        PermPhase::Requesting,
        "grace window stays pending"
    );
    app2.tick_mic_permission_with(
        5_000 + NO_DIALOG_PERMANENT_TIMEOUT_MS,
        PermissionProbe::denied(false, true),
        MicCapGate::Ready,
    );
    assert_eq!(app2.mic_perm.phase, PermPhase::DeniedPermanent);
    assert_eq!(
        app2.notices.get_key("mic-perm").map(|n| n.code),
        Some(NoticeCode::MicPermPermanent)
    );
}

#[test]
fn mic_negotiation_timeout_and_no_session_do_not_hang_or_prompt() {
    let mut app = make_app();
    app.start_mic_enable_with(
        1_000,
        PermissionProbe::denied(false, true),
        MicCapGate::WaitNegotiation,
    );
    assert!(app.mic_perm.needs_poll());
    assert!(app.mic_perm.waiting_on_gate);
    assert_eq!(app.mic_perm_requests, 0);
    let w = app.notices.get_key("mic-perm").expect("waiting");
    assert_eq!(w.code, NoticeCode::MicPermWaiting);
    assert_eq!(w.level, NoticeLevel::Info);

    app.tick_mic_permission_with(
        1_000 + NEGOTIATION_TIMEOUT_MS - 1,
        PermissionProbe::denied(false, true),
        MicCapGate::WaitNegotiation,
    );
    assert!(app.mic_perm.needs_poll());
    assert_eq!(app.mic_perm_requests, 0);

    app.tick_mic_permission_with(
        1_000 + NEGOTIATION_TIMEOUT_MS,
        PermissionProbe::denied(false, true),
        MicCapGate::WaitNegotiation,
    );
    assert!(!app.mic_perm.needs_poll());
    assert_eq!(app.mic_perm_requests, 0);
    assert_eq!(app.mic_enable_dispatches, 0);
    let t = app.notices.get_key("mic-perm").expect("timeout notice");
    assert_eq!(t.code, NoticeCode::MicNegotiationTimeout);
    assert_eq!(t.level, NoticeLevel::Warning);
    assert_eq!(t.action, Some(NoticeAction::RetryMic));

    // No active session: handle_mic_enable_click surfaces MicEnableFailed + RetryMic immediately.
    let mut app2 = make_app();
    assert!(app2.stream_handle().is_none());
    app2.handle_mic_enable_click();
    assert!(
        !app2.mic_perm.needs_poll(),
        "no hanging negotiation without session"
    );
    assert_eq!(app2.mic_perm_requests, 0);
    assert_eq!(app2.mic_enable_dispatches, 0);
    let f = app2
        .notices
        .get_key("mic-enable")
        .expect("mic-enable failure");
    assert_eq!(f.code, NoticeCode::MicEnableFailed);
    assert_eq!(f.action, Some(NoticeAction::RetryMic));
}

// ---------------------------------------------------------------------------
// 2. Session cleanup, notice action roundtrip, stop_input / Back non-clearing
// ---------------------------------------------------------------------------

#[test]
fn close_session_clears_only_old_session_notices_and_mic_pending() {
    let mut app = make_app();
    app.session_generation = 7;
    app.start_mic_enable_with(
        1_000,
        PermissionProbe::denied(false, true),
        MicCapGate::WaitNegotiation,
    );
    assert!(app.mic_perm.needs_poll());
    app.push_action_failure(
        "screen-switch",
        NoticeLevel::Warning,
        NoticeCode::ScreenSwitchFailed,
        "screen 2 failed",
        Some(NoticeAction::RetryScreen(2)),
    );
    app.notices.upsert_at(
        Instant::now(),
        "prefs-save",
        NoticeLevel::Warning,
        NoticeCode::PrefsSaveFailed,
        Some("disk full".to_owned()),
        None,
        true,
        0,
        Some(NoticeAction::RetryPrefsSave),
    );

    app.close_session();
    assert_eq!(app.session_generation, 8);
    assert!(
        app.notices.get_key("screen-switch").is_none(),
        "old session notice cleared"
    );
    assert!(
        app.notices.get_key("mic-perm").is_none(),
        "mic-perm cleared on close"
    );
    assert!(
        !app.mic_perm.needs_poll(),
        "pending mic intent cancelled on close"
    );
    assert!(
        app.notices.get_key("prefs-save").is_some(),
        "gen_id=0 global notice survives"
    );
}

#[test]
fn all_15_notice_actions_roundtrip_and_have_bilingual_labels() {
    let all = [
        NoticeAction::RetryScreen(3),
        NoticeAction::RetryPip(Some(2)),
        NoticeAction::RetryCamera(1),
        NoticeAction::RetryMic,
        NoticeAction::RetryMicPermission,
        NoticeAction::OpenSettings,
        NoticeAction::RetryStorageSettings,
        NoticeAction::RetryPullClipboard,
        NoticeAction::OpenClipboardCard,
        NoticeAction::RetryListRefresh,
        NoticeAction::RetryPrefsSave,
        NoticeAction::OpenDeviceList,
        NoticeAction::Relogin,
        NoticeAction::RequestNotifications,
        NoticeAction::OpenTransferList,
    ];
    assert_eq!(all.len(), 15);
    for a in all {
        let ui = notice_action_to_ui(a);
        assert_eq!(ui_action_to_notice(ui), a, "action roundtrip {a:?}");
        let zh = notice_action_label(a, TextLang::Zh);
        let en = notice_action_label(a, TextLang::En);
        assert!(!zh.is_empty() && zh.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));
        assert!(
            !en.is_empty() && en.is_ascii(),
            "EN action label is ASCII: {en}"
        );
    }
}

#[test]
fn notice_action_dispatch_pure_navigation_and_open_clipboard_and_notif() {
    let mut app = make_app();
    app.screen = Screen::SignIn;
    app.clipboard_card_mode = ClipboardCardMode::Capsule;
    app.clipboard_dismissed = true;
    app.execute_notice_action(NoticeAction::OpenClipboardCard);
    assert_eq!(app.clipboard_card_mode, ClipboardCardMode::Expanded);
    assert!(!app.clipboard_dismissed);

    app.screen = Screen::Audio;
    app.execute_notice_action(NoticeAction::OpenDeviceList);
    assert_eq!(app.screen, Screen::Devices);
    assert!(app.settings_subpage.is_none());

    // OpenTransferList with no session/transport safely falls back to device list.
    app.screen = Screen::Viewer;
    app.open = None;
    app.session_device_id = None;
    app.execute_notice_action(NoticeAction::OpenTransferList);
    assert_eq!(app.screen, Screen::Devices);

    // RequestNotifications clears its notice key and is a safe no-op on host.
    app.notices.upsert_at(
        Instant::now(),
        "notification-perm",
        NoticeLevel::Info,
        NoticeCode::NotificationPermOptional,
        None,
        Some(Duration::from_secs(5)),
        false,
        0,
        Some(NoticeAction::RequestNotifications),
    );
    app.execute_notice_action(NoticeAction::RequestNotifications);
    assert!(app.notices.get_key("notification-perm").is_none());

    // RetryListRefresh without token does not start a network refresh.
    app.token.clear();
    app.screen = Screen::Viewer;
    app.refreshing = false;
    app.execute_notice_action(NoticeAction::RetryListRefresh);
    assert!(!app.refreshing);

    // UI Dismiss / ToggleDetail / RunAction pipeline.
    app.push_action_failure(
        "screen-switch",
        NoticeLevel::Warning,
        NoticeCode::ScreenSwitchFailed,
        "detail chain",
        Some(NoticeAction::RetryScreen(4)),
    );
    let id = app.notices.get_key("screen-switch").unwrap().id;
    app.handle_notice_ui_events(vec![NoticeUiEvent::ToggleDetail(id)]);
    assert!(app.notices.get(id).unwrap().expanded);
    app.handle_notice_ui_events(vec![NoticeUiEvent::Dismiss(id)]);
    assert!(app.notices.get_key("screen-switch").is_none());

    app.push_action_failure(
        "clipboard-test",
        NoticeLevel::Info,
        NoticeCode::ClipboardPullRequested,
        "",
        Some(NoticeAction::OpenClipboardCard),
    );
    let id2 = app.notices.get_key("clipboard-test").unwrap().id;
    app.handle_notice_ui_events(vec![NoticeUiEvent::RunAction(
        id2,
        notice_action_to_ui(NoticeAction::OpenClipboardCard),
    )]);
    assert!(
        app.notices.get_key("clipboard-test").is_none(),
        "source notice dismissed on action"
    );
    assert_eq!(app.clipboard_card_mode, ClipboardCardMode::Expanded);
}

#[test]
fn stop_input_and_back_never_wipe_live_notices_and_async_gen_checked() {
    let mut app = make_app();
    app.push_action_failure(
        "screen-switch",
        NoticeLevel::Warning,
        NoticeCode::ScreenSwitchFailed,
        "screen switch anyhow chain",
        Some(NoticeAction::RetryScreen(2)),
    );
    app.stop_input();
    assert!(
        app.notices.get_key("screen-switch").is_some(),
        "stop_input must not clear notices"
    );

    app.screen = Screen::Audio;
    app.video = None;
    app.connecting = false;
    app.open = Some("a2b3c4d5e6f7g2h3".to_owned());
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    app.execute_back(BackAction::LeaveSubScreen, &ctx);
    assert!(
        app.notices.get_key("screen-switch").is_some(),
        "back navigation never clears TTL notices"
    );
    app.execute_back(BackAction::LeaveDeviceDetail, &ctx);
    assert!(app.notices.get_key("screen-switch").is_some());

    // Async worker notices: matching gen_id applied + override rolled back; stale gen_id ignored.
    app.notices.dismiss_key("screen-switch");
    app.session_generation = 42;
    app.current_screen_override = Some(5);
    app.pip_screen = Some(4);
    app.async_notice_tx
        .send(crate::session_actions::AsyncSessionNotice {
            session_gen: 99,
            code: NoticeCode::ScreenSwitchFailed,
            detail: "stale session error".to_owned(),
            action: Some(NoticeAction::RetryScreen(5)),
            clear_screen_if: Some(5),
            clear_pip_if: None,
        })
        .unwrap();
    app.async_notice_tx
        .send(crate::session_actions::AsyncSessionNotice {
            session_gen: 42,
            code: NoticeCode::PipSwitchFailed,
            detail: "pip failed".to_owned(),
            action: Some(NoticeAction::RetryPip(Some(4))),
            clear_screen_if: None,
            clear_pip_if: Some(4),
        })
        .unwrap();
    app.poll_w12();
    assert!(
        app.notices.get_key("screen-switch").is_none(),
        "stale gen_id async notice dropped"
    );
    assert_eq!(
        app.current_screen_override,
        Some(5),
        "stale gen_id never rolls back override"
    );
    let pip = app
        .notices
        .get_key("pip-switch")
        .expect("pip failure notice queued");
    assert_eq!(pip.detail.as_deref(), Some("pip failed"));
    assert_eq!(pip.action, Some(NoticeAction::RetryPip(Some(4))));
    assert_eq!(
        app.pip_screen, None,
        "matching gen_id rolls back pip override"
    );

    // TTL expiry via expire_at vs persistent items.
    let now = Instant::now();
    let mut q = crate::notices::NoticeQueue::new();
    q.upsert_at(
        now,
        "short",
        NoticeLevel::Info,
        NoticeCode::StorageAccessGranted,
        None,
        Some(Duration::from_secs(5)),
        false,
        0,
        None,
    );
    q.upsert_at(
        now,
        "forever",
        NoticeLevel::Warning,
        NoticeCode::PrefsSaveFailed,
        None,
        None,
        true,
        0,
        None,
    );
    q.expire_at(now + Duration::from_secs(5) + Duration::from_millis(1));
    assert!(q.get_key("short").is_none());
    assert!(q.get_key("forever").is_some());
}

#[test]
fn sync_condition_removes_when_condition_clears_and_repaint_delay_is_exact() {
    let mut app = make_app();
    app.connection_notice = Some("reconnecting test");
    app.poll_w12();
    let n = app
        .notices
        .get_key("connection-notice")
        .expect("condition active shows");
    assert!(n.persistent);
    assert_eq!(n.detail.as_deref(), Some("reconnecting test"));
    app.connection_notice = None;
    app.poll_w12();
    assert!(
        app.notices.get_key("connection-notice").is_none(),
        "condition false auto-removes"
    );

    assert_eq!(
        crate::next_notice_repaint_delay(&app.notices, true, Instant::now()),
        Some(Duration::from_millis(180))
    );
    let now = Instant::now();
    let mut q = crate::notices::NoticeQueue::new();
    assert_eq!(crate::next_notice_repaint_delay(&q, false, now), None);
    q.upsert_at(
        now,
        "t",
        NoticeLevel::Info,
        NoticeCode::StorageAccessGranted,
        None,
        Some(default_ttl(NoticeLevel::Info)),
        false,
        0,
        None,
    );
    q.upsert_at(
        now,
        "p",
        NoticeLevel::Warning,
        NoticeCode::PrefsSaveFailed,
        None,
        Some(Duration::from_secs(1)),
        true,
        0,
        None,
    );
    assert_eq!(
        crate::next_notice_repaint_delay(&q, false, now),
        Some(Duration::from_secs(5)),
        "persistent short TTL never schedules a repaint"
    );
    assert_eq!(
        crate::next_notice_repaint_delay(&q, false, now + Duration::from_secs(10)),
        Some(Duration::from_millis(1)),
        "elapsed TTL clamps to >=1ms"
    );
}

// ---------------------------------------------------------------------------
// 3. prefs_warning persistence & recovery (prompt recipe)
// ---------------------------------------------------------------------------

#[test]
fn prefs_warning_persistent_visible_and_clears_after_successful_retry() {
    let mut app = make_app();
    app.store = None;
    app.save_preferences();
    assert!(app.prefs_warning.is_none());
    assert!(app.notices.get_key("prefs-save").is_none());

    let dir = crate::prefs::tempdir::Dir::new();
    app.store = Some(crate::prefs::Store::new(dir.path()));
    app.save_preferences();
    assert!(app.prefs_warning.is_none());

    let staging_dir = dir.path().join("preferences.json.new");
    std::fs::create_dir(&staging_dir).unwrap();
    app.save_preferences();
    assert!(
        app.prefs_warning.is_some(),
        "save failure sets prefs_warning"
    );
    let n = app
        .notices
        .get_key("prefs-save")
        .expect("prefs-save notice");
    assert!(n.persistent);
    assert_eq!(n.level, NoticeLevel::Warning);
    assert_eq!(n.code, NoticeCode::PrefsSaveFailed);
    assert_eq!(n.action, Some(NoticeAction::RetryPrefsSave));
    assert_eq!(n.session_gen, 0);
    assert!(n.detail.as_deref().is_some_and(|d| !d.is_empty()));
    let pid = n.id;

    app.notices
        .expire_at(Instant::now() + Duration::from_secs(120));
    assert!(
        app.notices.get_key("prefs-save").is_some(),
        "persistent notice survives TTL"
    );

    let items = crate::build_notice_items(&app.notices, TextLang::Zh);
    let it = items.iter().find(|it| it.id == pid).expect("mapped item");
    assert_eq!(
        it.text,
        notice_text(NoticeCode::PrefsSaveFailed, TextLang::Zh)
    );
    assert_ne!(
        it.text,
        app.prefs_warning.clone().unwrap(),
        "main text is category sentence not raw chain"
    );
    assert_eq!(it.detail.as_deref(), app.prefs_warning.as_deref());
    assert_eq!(it.action_label, "重试保存");
    assert!(it.detail.is_some());
    let items_en = crate::build_notice_items(&app.notices, TextLang::En);
    assert_eq!(
        items_en
            .iter()
            .find(|it| it.id == pid)
            .unwrap()
            .action_label,
        "Retry save"
    );
    assert_eq!(it.level, UiNoticeLevel::Warning);
    assert!(it.action.is_some());

    // Global non-viewer overlay places the warning inside safe area on portrait & landscape.
    for safe in [
        Rect::from_min_size(pos2(0.0, 24.0), vec2(360.0, 740.0)),
        Rect::from_min_size(pos2(0.0, 20.0), vec2(891.0, 340.0)),
    ] {
        let rects = nu::nonviewer_notice_rects(safe, &items);
        assert_eq!(rects.len(), items.len().min(nu::MAX_VISIBLE));
        for r in rects {
            assert!(r.left() >= safe.left() - 0.01 && r.right() <= safe.right() + 0.01);
            assert!(r.top() >= safe.top() - 0.01 && r.bottom() <= safe.bottom() + 0.01);
        }
    }

    // Retry while still unwritable: source dismissed first, then failure re-upserts warning.
    app.execute_notice_action(NoticeAction::RetryPrefsSave);
    assert!(app.prefs_warning.is_some());
    assert!(app.notices.get_key("prefs-save").is_some());

    // Remove blocking staging dir and retry through UI RunAction -> clears warning & notice.
    std::fs::remove_dir(&staging_dir).unwrap();
    let pid = app.notices.get_key("prefs-save").unwrap().id;
    app.handle_notice_ui_events(vec![NoticeUiEvent::RunAction(
        pid,
        UiNoticeAction::RetryPrefsSave,
    )]);
    assert!(app.prefs_warning.is_none());
    assert!(app.notices.get_key("prefs-save").is_none());
    assert!(
        dir.path().join("preferences.json").exists(),
        "preferences written after recovery"
    );

    // close_session never wipes gen_id=0 prefs warning.
    std::fs::create_dir(&staging_dir).unwrap();
    app.save_preferences();
    app.close_session();
    assert!(app.notices.get_key("prefs-save").is_some());
}

// ---------------------------------------------------------------------------
// 4. Storage settings round-trip pure state machine
// ---------------------------------------------------------------------------

#[test]
fn storage_return_step_handles_grant_focus_return_and_denied_once() {
    // Not pending: no-op.
    assert_eq!(
        storage_return_step(StorageReturnInput {
            pending: false,
            granted: true,
            window_focused: true,
            saw_unfocused: false,
            elapsed_ms: 0,
        }),
        (false, false, StorageReturnEvent::None)
    );

    // Granted immediately wins even while unfocused.
    assert_eq!(
        storage_return_step(StorageReturnInput {
            pending: true,
            granted: true,
            window_focused: false,
            saw_unfocused: false,
            elapsed_ms: 10,
        }),
        (false, false, StorageReturnEvent::Granted)
    );

    // Unfocused on settings page: stays pending.
    let (p, saw, ev) = storage_return_step(StorageReturnInput {
        pending: true,
        granted: false,
        window_focused: false,
        saw_unfocused: false,
        elapsed_ms: 100,
    });
    assert!(p && saw && ev == StorageReturnEvent::None);

    // Back focused without grant after unfocused: one StillDeniedReturned, stops pending.
    assert_eq!(
        storage_return_step(StorageReturnInput {
            pending: p,
            granted: false,
            window_focused: true,
            saw_unfocused: saw,
            elapsed_ms: 200,
        }),
        (false, true, StorageReturnEvent::StillDeniedReturned)
    );

    // Fast focus bounce inside grace window (<1500ms without unfocused) keeps waiting.
    assert_eq!(
        storage_return_step(StorageReturnInput {
            pending: true,
            granted: false,
            window_focused: true,
            saw_unfocused: false,
            elapsed_ms: 500,
        }),
        (true, false, StorageReturnEvent::None)
    );
    // Past grace window with focus returns StillDeniedReturned (never fake infinite wait).
    assert_eq!(
        storage_return_step(StorageReturnInput {
            pending: true,
            granted: false,
            window_focused: true,
            saw_unfocused: false,
            elapsed_ms: 1_500,
        }),
        (false, false, StorageReturnEvent::StillDeniedReturned)
    );
}

// ---------------------------------------------------------------------------
// 5. Clipboard Expanded / Capsule gates, Back, X and DismissOffer with real Clipboard
// ---------------------------------------------------------------------------

static CLIP_TEST_LOCK: Mutex<()> = Mutex::new(());

struct GlobalClipGuard;
impl Drop for GlobalClipGuard {
    fn drop(&mut self) {
        crate::net::set_test_clipboard(None);
    }
}

fn with_test_clipboard(
    cb: crate::clipboard::Clipboard,
) -> (MutexGuard<'static, ()>, GlobalClipGuard) {
    let guard = CLIP_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    crate::net::set_test_clipboard(Some(cb));
    (guard, GlobalClipGuard)
}

fn active_dl() -> crate::clipboard::ClipboardDownloadProgress {
    crate::clipboard::ClipboardDownloadProgress {
        active: true,
        done_bytes: 450,
        total_bytes: 1_000,
        done_files: 0,
        total_files: 1,
        message: "downloading".to_owned(),
        outcome: crate::clipboard::ClipboardDownloadOutcome::Active,
    }
}

#[test]
fn clipboard_capsule_never_blocks_input_or_restore_gate_or_route() {
    assert!(!clipboard_blocks_input_pure(
        ClipboardCardMode::Capsule,
        false
    ));
    assert!(!clipboard_blocks_input_pure(
        ClipboardCardMode::Capsule,
        true
    ));
    assert!(clipboard_blocks_input_pure(
        ClipboardCardMode::Expanded,
        true
    ));
    assert!(!clipboard_blocks_input_pure(
        ClipboardCardMode::Expanded,
        false
    ));

    assert!(!app_gate(clipboard_blocks_input_pure(
        ClipboardCardMode::Capsule,
        true
    )));
    assert!(app_gate(clipboard_blocks_input_pure(
        ClipboardCardMode::Expanded,
        true
    )));

    // Capsule in OverlayInputs / viewer_input_route_plan never sets input_blocked.
    let gates = crate::input_router::OverlayInputs {
        clipboard_overlay: clipboard_blocks_input_pure(ClipboardCardMode::Capsule, true),
        drawing_overlay: false,
        sheet_open: false,
    };
    assert!(!gates.blocks_remote_input());
    let (active, blocked, _) = crate::viewer_input_route_plan(
        true,
        true,
        false,
        clipboard_blocks_input_pure(ClipboardCardMode::Capsule, true),
        false,
        false,
        true,
        false,
    );
    assert!(active && !blocked);
    let (_, blocked_exp, _) = crate::viewer_input_route_plan(
        true,
        true,
        false,
        clipboard_blocks_input_pure(ClipboardCardMode::Expanded, true),
        false,
        false,
        true,
        false,
    );
    assert!(blocked_exp);

    // Pure Back transitions.
    assert_eq!(
        clipboard_back_transition_pure(ClipboardCardMode::Expanded, true),
        (ClipboardCardMode::Capsule, false)
    );
    assert_eq!(
        clipboard_back_transition_pure(ClipboardCardMode::Expanded, false),
        (ClipboardCardMode::Expanded, true)
    );
    assert_eq!(
        clipboard_back_transition_pure(ClipboardCardMode::Capsule, true),
        (ClipboardCardMode::Capsule, false)
    );

    // W-03 compute_back matrix: Expanded consumes -> DismissClipboardOverlay; Capsule passes through.
    let base = BackState {
        screen: Screen::Viewer,
        hud_visible: true,
        ..BackState::default()
    };
    let expanded_bs = BackState {
        clipboard_overlay: true,
        ..base
    };
    assert_eq!(
        compute_back(&expanded_bs),
        BackAction::DismissClipboardOverlay
    );
    let capsule_bs = BackState {
        clipboard_overlay: false,
        ..base
    };
    assert_ne!(
        compute_back(&capsule_bs),
        BackAction::DismissClipboardOverlay
    );
}

fn app_gate(clipboard_blocks: bool) -> bool {
    let app = make_app();
    app.restore_gate_snapshot(clipboard_blocks)
        .clipboard_card_blocks_input
}

#[test]
fn clipboard_real_back_minimizes_x_closes_and_cleans_offer_download_result_notified() {
    let cb = crate::clipboard::Clipboard::with_options(false, true);
    cb.test_seed_offer_and_download(Some(77), active_dl());
    let (_guard, _cleanup) = with_test_clipboard(cb.clone());

    let mut app = make_app();
    app.screen = Screen::Viewer;
    app.clipboard_card_mode = ClipboardCardMode::Expanded;
    app.clipboard_dismissed = false;
    app.clipboard_dl_seen_active = false;

    // Poll while active arms completion tracking.
    app.poll_clipboard_state();
    assert!(app.clipboard_dl_seen_active);
    assert!(app.clipboard_expanded_open());
    assert!(app.clipboard_blocks_input());
    let ctx = egui::Context::default();
    assert!(app.back_state(&ctx).clipboard_overlay);

    // Back on Expanded during download -> Capsule, still open, download NOT cancelled.
    app.execute_back(BackAction::DismissClipboardOverlay, &ctx);
    assert_eq!(app.clipboard_card_mode, ClipboardCardMode::Capsule);
    assert!(!app.clipboard_dismissed);
    assert!(
        !cb.test_download_cancel_requested(),
        "Back never cancels download"
    );
    assert!(cb.download_progress().active);
    assert!(!app.clipboard_blocks_input());
    assert!(
        !app.back_state(&ctx).clipboard_overlay,
        "Capsule not registered as back overlay"
    );
    assert_ne!(
        compute_back(&app.back_state(&ctx)),
        BackAction::DismissClipboardOverlay
    );
    let model = app
        .clipboard_overlay_model()
        .expect("capsule model visible");
    assert!(model.capsule);
    assert!(
        model.capsule_text.contains("45%"),
        "capsule shows short progress: {}",
        model.capsule_text
    );

    // X close on Capsule while download active: hides card, keeps download running (no cancel).
    app.close_clipboard_card();
    assert!(app.clipboard_dismissed);
    assert!(app.clipboard_overlay_model().is_none());
    assert!(
        !cb.test_download_cancel_requested(),
        "X close never cancels active download"
    );
    assert!(cb.download_progress().active);

    // Background download finishes after card closed -> completion notice still surfaces.
    cb.test_seed_offer_and_download(
        None,
        crate::clipboard::ClipboardDownloadProgress {
            active: false,
            done_bytes: 1_000,
            total_bytes: 1_000,
            done_files: 1,
            total_files: 1,
            message: "已保存到 /sdcard/Download/Clipboard".to_owned(),
            outcome: crate::clipboard::ClipboardDownloadOutcome::Done,
        },
    );
    app.poll_clipboard_state();
    let done = app
        .notices
        .get_key("clipboard-download-result")
        .expect("download done notice even after card closed");
    assert_eq!(done.code, NoticeCode::ClipboardDownloadDone);
    assert_eq!(done.level, NoticeLevel::Info);
    assert!(
        done.detail
            .as_deref()
            .is_some_and(|d| d.contains("Clipboard"))
    );

    // Failure path after minimize also produces recoverable notice with OpenClipboardCard action.
    let mut app2 = make_app();
    app2.clipboard_dismissed = false;
    app2.clipboard_card_mode = ClipboardCardMode::Capsule;
    cb.test_seed_offer_and_download(Some(88), active_dl());
    app2.poll_clipboard_state();
    cb.test_seed_offer_and_download(
        None,
        crate::clipboard::ClipboardDownloadProgress {
            active: false,
            done_bytes: 10,
            total_bytes: 1_000,
            message: "磁盘空间不足 detail".to_owned(),
            outcome: crate::clipboard::ClipboardDownloadOutcome::Failed,
            ..Default::default()
        },
    );
    app2.poll_clipboard_state();
    let fail = app2
        .notices
        .get_key("clipboard-download-result")
        .expect("download failed notice");
    assert_eq!(fail.code, NoticeCode::ClipboardDownloadFailed);
    assert_ne!(fail.level, NoticeLevel::Info);
    assert_eq!(fail.action, Some(NoticeAction::OpenClipboardCard));
    assert_eq!(fail.detail.as_deref(), Some("磁盘空间不足 detail"));

    // Distinguish DismissOffer (ignore this offer, keep card open) vs X close (close card + clear offer).
    cb.test_seed_offer_and_download(
        Some(99),
        crate::clipboard::ClipboardDownloadProgress::default(),
    );
    let mut app3 = make_app();
    app3.clipboard_card_mode = ClipboardCardMode::Expanded;
    app3.clipboard_dismissed = false;
    app3.handle_clipboard_ui_events(vec![ClipboardUiEvent::DismissOffer]);
    assert!(
        cb.files_offer().is_none(),
        "DismissOffer clears pending files offer"
    );
    assert!(
        !app3.clipboard_dismissed,
        "ignoring offer does not close whole card view"
    );
    assert_eq!(app3.clipboard_card_mode, ClipboardCardMode::Expanded);

    cb.test_seed_offer_and_download(
        Some(100),
        crate::clipboard::ClipboardDownloadProgress::default(),
    );
    assert!(cb.files_offer().is_some());
    app3.close_clipboard_card();
    assert!(app3.clipboard_dismissed);
    assert!(
        cb.files_offer().is_none(),
        "X close cleans files_offer so old offer never re-pops"
    );

    // Back on Expanded with NO download closes view (does not cancel download, offer handled cleanly).
    cb.test_seed_offer_and_download(
        Some(101),
        crate::clipboard::ClipboardDownloadProgress::default(),
    );
    app3.clipboard_dismissed = false;
    app3.clipboard_card_mode = ClipboardCardMode::Expanded;
    app3.clipboard_back_dismiss();
    assert!(app3.clipboard_dismissed);
    assert_eq!(app3.clipboard_card_mode, ClipboardCardMode::Expanded);
    assert!(!cb.test_download_cancel_requested());
}

// ---------------------------------------------------------------------------
// 6. Device list: 4 empty states, fixed refresh/logout rects, refresh lifecycle
// ---------------------------------------------------------------------------

#[test]
fn device_list_four_empty_state_classifier_matrix() {
    use crate::i18n::Lang;
    use crate::i18n::devices::{DeviceListEmptyKind as K, empty_title};
    use devices::classify_device_list_state as classify;

    assert_eq!(
        classify(false, true, true, true, true),
        None,
        "non-empty list has rows"
    );
    assert_eq!(classify(true, true, true, false, false), Some(K::Loading));
    assert_eq!(
        classify(true, false, false, true, false),
        Some(K::OfflineUncached)
    );
    assert_eq!(
        classify(true, true, false, true, true),
        Some(K::RequestFailed)
    );
    assert_eq!(
        classify(true, true, false, true, false),
        Some(K::EmptyAccount)
    );

    // All four titles and bodies are distinct, non-empty bilingual strings.
    let mut zh_titles = Vec::new();
    for kind in K::ALL {
        let zh = crate::i18n::devices::empty_title(Lang::Zh, kind);
        let en = crate::i18n::devices::empty_title(Lang::En, kind);
        let zb = crate::i18n::devices::empty_body(Lang::Zh, kind);
        let eb = crate::i18n::devices::empty_body(Lang::En, kind);
        assert!(!zh.is_empty() && !en.is_empty() && !zb.is_empty() && !eb.is_empty());
        zh_titles.push(zh);
    }
    zh_titles.sort_unstable();
    zh_titles.dedup();
    assert_eq!(zh_titles.len(), 4, "four distinct empty-state titles");
    assert!(empty_title(Lang::Zh, K::Loading).contains("加载"));
}

fn draw_devices(
    ctx: &egui::Context,
    size: Vec2,
    events: Vec<Event>,
    f: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    let mut f = f;
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        egui::CentralPanel::default()
            .frame(controls::page_frame(ui.available_width()))
            .show(ui, |ui| f(ui));
    });
    out.textures_delta.clear();
    out
}

fn walk_text_contains(sh: &Shape, needle: &str, out: &mut Vec<Rect>) {
    match sh {
        Shape::Text(t) if t.galley.job.text.contains(needle) => {
            out.push(Rect::from_min_size(t.pos, t.galley.size()));
        }
        Shape::Vec(v) => {
            for s in v {
                walk_text_contains(s, needle, out);
            }
        }
        _ => {}
    }
}

fn find_text_any(out: &egui::FullOutput, needles: &[&str]) -> Option<Rect> {
    let mut found = Vec::new();
    for c in &out.shapes {
        for n in needles {
            walk_text_contains(&c.shape, n, &mut found);
        }
    }
    found.into_iter().next()
}

fn smallest_rect_at(sh: &Shape, point: Pos2, best: &mut Option<Rect>) {
    match sh {
        Shape::Rect(r) if r.rect.contains(point) => {
            if best.is_none_or(|b| r.rect.area() < b.area()) {
                *best = Some(r.rect);
            }
        }
        Shape::Vec(v) => {
            for s in v {
                smallest_rect_at(s, point, best);
            }
        }
        _ => {}
    }
}

fn button_rect_for_text(out: &egui::FullOutput, needles: &[&str]) -> Rect {
    let center = find_text_any(out, needles)
        .expect("button label drawn")
        .center();
    let mut best = None;
    for c in &out.shapes {
        smallest_rect_at(&c.shape, center, &mut best);
    }
    best.expect("button background rect")
}

fn tap_devices<T: Default>(
    ctx: &egui::Context,
    pos: Pos2,
    mut f: impl FnMut(&mut egui::Ui) -> T,
) -> T {
    for _ in 0..2 {
        let _ = draw_devices(ctx, vec2(411.0, 891.0), vec![], |ui| {
            let _ = f(ui);
        });
    }
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let _ = draw_devices(
        ctx,
        vec2(411.0, 891.0),
        vec![Event::PointerMoved(pos), button(true)],
        |ui| {
            let _ = f(ui);
        },
    );
    let mut last = None;
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(411.0, 891.0))),
            events: vec![button(false), Event::PointerGone],
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, |ui| last = Some(f(ui)));
        },
    );
    out.textures_delta.clear();
    last.unwrap_or_default()
}

#[test]
fn device_header_fixed_refresh_and_logout_rects_idle_vs_busy_zero_shift() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let size = vec2(411.0, 891.0);

    let mut idle = devices::ListAction::default();
    let mut busy = devices::ListAction::default();
    for _ in 0..2 {
        let _ = draw_devices(&ctx, size, vec![], |ui| {
            idle = devices::header(ui, 3, true, false, "已同步 3 台设备");
        });
        let _ = draw_devices(&ctx, size, vec![], |ui| {
            busy = devices::header(ui, 3, true, true, "已同步 3 台设备");
        });
    }
    let r_idle = idle.refresh_rect.expect("refresh rect recorded");
    let r_busy = busy.refresh_rect.expect("refresh rect recorded");
    let l_idle = idle.logout_rect.expect("logout rect recorded");
    let l_busy = busy.logout_rect.expect("logout rect recorded");
    assert_eq!(
        r_idle, r_busy,
        "refresh outer rect identical (0 error) idle vs busy"
    );
    assert_eq!(
        l_idle, l_busy,
        "logout outer rect identical (0 error) idle vs busy"
    );
    assert!(r_idle.width() >= 48.0 && r_idle.height() >= 48.0);
    assert!(l_idle.width() >= 48.0 && l_idle.height() >= 48.0);
    let sep_x = (r_idle.left() - l_idle.right()).max(l_idle.left() - r_idle.right());
    assert!(
        sep_x >= 8.0 - 0.01,
        "gap between refresh and logout >=8dp, got {sep_x}"
    );
    assert!(l_idle.width() >= 72.0);

    // Busy spinner tap never fires refresh; idle tap fires refresh once.
    let c = r_busy.center();
    let mut act = devices::ListAction::default();
    for _ in 0..2 {
        let _ = draw_devices(&ctx, size, vec![], |ui| {
            act = devices::header(ui, 3, true, true, "");
        });
    }
    for events in [
        vec![
            Event::PointerMoved(c),
            Event::PointerButton {
                pos: c,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        vec![
            Event::PointerButton {
                pos: c,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
            Event::PointerGone,
        ],
    ] {
        let _ = draw_devices(&ctx, size, events, |ui| {
            act = devices::header(ui, 3, true, true, "");
        });
    }
    assert!(
        !act.refresh,
        "busy spinner never triggers duplicate refresh"
    );

    // Visible short text labels drawn for refresh and logout (ZH or EN).
    let out_idle = draw_devices(&ctx, size, vec![], |ui| {
        let _ = devices::header(ui, 3, true, false, "");
    });
    let dt_zh = crate::i18n::devices::devices_t(crate::i18n::Lang::Zh);
    let dt_en = crate::i18n::devices::devices_t(crate::i18n::Lang::En);
    assert!(
        find_text_any(&out_idle, &[dt_zh.refresh, dt_en.refresh]).is_some(),
        "refresh has visible text label"
    );
    assert!(
        find_text_any(&out_idle, &["退出", "Sign out"]).is_some(),
        "logout has visible short text label"
    );
}

#[test]
fn device_list_renders_four_distinct_empty_states_and_retry_action() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let size = vec2(411.0, 891.0);
    use crate::i18n::Lang;
    use crate::i18n::devices::{DeviceListEmptyKind as K, empty_body, empty_title};

    let z_s = crate::login_strings::text_for(crate::login_strings::UiLang::Zh);
    let e_s = crate::login_strings::text_for(crate::login_strings::UiLang::En);

    // 1. Initial loading: shows loading title, never "还没有设备".
    let out = draw_devices(&ctx, size, vec![], |ui| {
        let _ = devices::list_with_options(ui, &[], true, "", true, false, "");
    });
    assert!(
        find_text_any(
            &out,
            &[
                empty_title(Lang::Zh, K::Loading),
                empty_title(Lang::En, K::Loading)
            ]
        )
        .is_some()
    );
    assert!(
        find_text_any(
            &out,
            &[
                empty_title(Lang::Zh, K::EmptyAccount),
                empty_title(Lang::En, K::EmptyAccount)
            ]
        )
        .is_none()
    );
    assert!(find_text_any(&out, &[empty_body(Lang::Zh, K::Loading)]).is_some());

    // 2. Offline uncached: offline title + retry button >=48dp; tap triggers refresh.
    let out = draw_devices(&ctx, size, vec![], |ui| {
        let _ = devices::list_with_options(ui, &[], false, "", false, true, "");
    });
    assert!(find_text_any(&out, &[z_s.offline_empty_title, e_s.offline_empty_title]).is_some());
    assert!(
        find_text_any(
            &out,
            &[
                empty_title(Lang::Zh, K::EmptyAccount),
                empty_title(Lang::En, K::EmptyAccount)
            ]
        )
        .is_none()
    );
    let retry_rect =
        button_rect_for_text(&out, &[z_s.offline_retry_button, e_s.offline_retry_button]);
    assert!(retry_rect.height() >= 48.0 - 0.01);
    let mut act = tap_devices(&ctx, retry_rect.center(), |ui| {
        devices::list_with_options(ui, &[], false, "", false, true, "")
    });
    assert!(act.refresh, "offline empty retry button requests refresh");

    // 3. Request failed: failure title + retry button; tap triggers refresh.
    let out = draw_devices(&ctx, size, vec![], |ui| {
        let _ = devices::list_with_options(ui, &[], true, z_s.network_unreachable, false, true, "");
    });
    assert!(
        find_text_any(
            &out,
            &[
                empty_title(Lang::Zh, K::RequestFailed),
                empty_title(Lang::En, K::RequestFailed)
            ]
        )
        .is_some()
    );
    let dt_zh = crate::i18n::devices::devices_t(Lang::Zh);
    let dt_en = crate::i18n::devices::devices_t(Lang::En);
    let fail_retry = button_rect_for_text(&out, &[dt_zh.retry, dt_en.retry]);
    assert!(fail_retry.height() >= 48.0 - 0.01);
    act = tap_devices(&ctx, fail_retry.center(), |ui| {
        devices::list_with_options(ui, &[], true, z_s.network_unreachable, false, true, "")
    });
    assert!(act.refresh, "request-failed retry button requests refresh");

    // 4. True empty account: account empty title + body, NO retry button.
    let out = draw_devices(&ctx, size, vec![], |ui| {
        let _ = devices::list_with_options(ui, &[], true, "", false, true, "");
    });
    assert!(
        find_text_any(
            &out,
            &[
                empty_title(Lang::Zh, K::EmptyAccount),
                empty_title(Lang::En, K::EmptyAccount)
            ]
        )
        .is_some()
    );
    assert!(
        find_text_any(
            &out,
            &[
                empty_body(Lang::Zh, K::EmptyAccount),
                empty_body(Lang::En, K::EmptyAccount)
            ]
        )
        .is_some()
    );
    assert!(find_text_any(&out, &[dt_zh.retry, dt_en.retry, z_s.offline_retry_button]).is_none());

    // Offline WITH cached rows: shows last_synced_at timestamp, cached count and stale rows.
    let rows = vec![DeviceRow {
        alias: "CachedPC".to_owned(),
        platform: "Windows".to_owned(),
        status: "online".to_owned(),
        device_id: "lztcza37enak3u76".to_owned(),
        ..Default::default()
    }];
    let out = draw_devices(&ctx, size, vec![], |ui| {
        let _ = devices::list_with_options(
            ui,
            &rows,
            false,
            z_s.offline_cached_fallback,
            false,
            true,
            "2026-12-24 10:00",
        );
    });
    assert!(
        find_text_any(&out, &["2026-12-24 10:00"]).is_some(),
        "last_synced_at timestamp shown"
    );
    assert!(
        find_text_any(&out, &["CachedPC"]).is_some(),
        "cached rows preserved"
    );
}

#[test]
fn detail_header_has_visible_refresh_label_and_working_buttons() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let dt_zh = crate::i18n::devices::devices_t(crate::i18n::Lang::Zh);
    let dt_en = crate::i18n::devices::devices_t(crate::i18n::Lang::En);
    let size = vec2(411.0, 891.0);

    let out = draw_devices(&ctx, size, vec![], |ui| {
        let _ = devices::detail_header(ui, false);
    });
    assert!(
        find_text_any(&out, &[dt_zh.refresh, dt_en.refresh]).is_some(),
        "detail header refresh has visible label"
    );

    let refresh_pos = button_rect_for_text(&out, &[dt_zh.refresh, dt_en.refresh]).center();
    let last = tap_devices(&ctx, refresh_pos, |ui| devices::detail_header(ui, false));
    assert!(
        last.refresh,
        "tapping labeled detail refresh triggers refresh"
    );
}

// ---------------------------------------------------------------------------
// 7. Refresh lifecycle: Disconnected / Ok / Err / start_refresh clears list_error
// ---------------------------------------------------------------------------

#[test]
fn refresh_result_disconnected_clears_refreshing_and_pushes_notice() {
    let mut app = make_app();
    let (tx, rx) =
        std::sync::mpsc::channel::<(u64, Result<Vec<DeviceRow>, crate::net::ListError>)>();
    drop(tx); // sender dropped while task still marked refreshing
    app.refresh_result = Some(rx);
    app.refreshing = true;
    app.list_error = String::new();

    app.poll_login_results();
    assert!(
        !app.refreshing,
        "Disconnected clears refreshing immediately"
    );
    assert!(app.refresh_result.is_none(), "channel receiver cleared");
    assert!(app.refresh_cancel.is_none());
    assert!(
        !app.list_error.is_empty(),
        "list_error populated for empty state"
    );
    let n = app
        .notices
        .get_key("list-refresh")
        .expect("list refresh notice");
    assert_eq!(n.code, NoticeCode::ListRefreshFailed);
    assert_eq!(n.action, Some(NoticeAction::RetryListRefresh));

    // Start a new refresh immediately clears old list_error and old list-refresh notice
    // while keeping previously shown devices (no flash-empty).
    let mut app2 = make_app();
    app2.token = "w12-token".to_owned();
    app2.server = "https://127.0.0.1:1".to_owned();
    app2.refreshing = false;
    app2.devices = vec![DeviceRow {
        alias: "KeepMe".to_owned(),
        device_id: "lztcza37enak3u76".to_owned(),
        ..Default::default()
    }];
    app2.list_error = "old failure".to_owned();
    app2.notices.upsert_at(
        Instant::now(),
        "list-refresh",
        NoticeLevel::Warning,
        NoticeCode::ListRefreshFailed,
        Some("old".to_owned()),
        Some(Duration::from_secs(8)),
        false,
        0,
        Some(NoticeAction::RetryListRefresh),
    );
    app2.start_refresh();
    assert!(app2.refreshing);
    assert!(
        app2.list_error.is_empty(),
        "start_refresh clears old list_error"
    );
    assert!(
        app2.notices.get_key("list-refresh").is_none(),
        "start_refresh clears old notice"
    );
    assert_eq!(
        app2.devices.len(),
        1,
        "existing rows never cleared on refresh start"
    );

    // Clean up spawned task so it never touches shared state after test ends.
    app2.refresh_generation = app2.refresh_generation.wrapping_add(1);
    if let Some(c) = app2.refresh_cancel.take() {
        c.cancel();
    }
    if let Some(t) = app2.refresh_task.take() {
        t.abort();
    }
    app2.refresh_result = None;
    app2.refreshing = false;
}

#[test]
fn refresh_result_ok_updates_devices_count_and_last_synced_at_and_dismisses_notice() {
    let dir = crate::prefs::tempdir::Dir::new();
    let mut app = make_app();
    app.store = Some(crate::prefs::Store::new(dir.path()));
    app.preferences.last_synced_at = 0;
    app.list_error = "previous error".to_owned();
    app.notices.upsert_at(
        Instant::now(),
        "list-refresh",
        NoticeLevel::Warning,
        NoticeCode::ListRefreshFailed,
        None,
        Some(Duration::from_secs(8)),
        false,
        0,
        Some(NoticeAction::RetryListRefresh),
    );
    let gen_id = app.refresh_generation;
    let (tx, rx) = std::sync::mpsc::channel();
    app.refresh_result = Some(rx);
    app.refreshing = true;
    let rows = vec![
        DeviceRow {
            alias: "A".to_owned(),
            device_id: "lztcza37enak3u76".to_owned(),
            ..Default::default()
        },
        DeviceRow {
            alias: "B".to_owned(),
            device_id: "m4rf7w2qk6dt5nxe".to_owned(),
            ..Default::default()
        },
    ];
    tx.send((gen_id, Ok(rows))).unwrap();
    app.poll_login_results();
    assert!(!app.refreshing);
    assert!(app.refresh_result.is_none());
    assert_eq!(app.devices.len(), 2);
    assert!(app.list_error.is_empty());
    assert!(
        app.preferences.last_synced_at > 0,
        "last_synced_at updated on success"
    );
    assert!(app.devices_loaded_once);
    assert!(app.notices.get_key("list-refresh").is_none());
    assert!(
        app.status.contains('2'),
        "status updates device count: {}",
        app.status
    );
    assert!(
        dir.path().join("preferences.json").exists(),
        "last_synced_at persisted"
    );

    // Err(Failed) sets list_error and pushes ListRefreshFailed notice.
    let gen2 = app.refresh_generation;
    let (tx2, rx2) = std::sync::mpsc::channel();
    app.refresh_result = Some(rx2);
    app.refreshing = true;
    tx2.send((gen2, Err(crate::net::ListError::Failed)))
        .unwrap();
    app.poll_login_results();
    assert!(!app.refreshing);
    assert!(!app.list_error.is_empty());
    assert_eq!(
        app.notices.get_key("list-refresh").map(|n| n.code),
        Some(NoticeCode::ListRefreshFailed)
    );
    assert_eq!(app.devices.len(), 2, "failed refresh keeps last known rows");
}

// ---------------------------------------------------------------------------
// 8. detail_row touch tap expands full text (not just hover tooltip)
// ---------------------------------------------------------------------------

fn detail_row_frame(
    ctx: &egui::Context,
    label: &str,
    value: &str,
) -> (egui::FullOutput, bool, f32) {
    let mut clicked = false;
    let mut pitch = 0.0;
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(411.0, 891.0))),
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, |ui| {
                    let y0 = ui.next_widget_position().y;
                    clicked = controls::detail_row(ui, label, value);
                    pitch = ui.next_widget_position().y - y0;
                });
        },
    );
    out.textures_delta.clear();
    (out, clicked, pitch)
}

fn all_galley_rows(sh: &Shape, needle: &str, acc: &mut Vec<usize>) {
    match sh {
        Shape::Text(t) if t.galley.job.text == needle => {
            acc.push(t.galley.rows.len());
        }
        Shape::Vec(v) => {
            for s in v {
                all_galley_rows(s, needle, acc);
            }
        }
        _ => {}
    }
}

#[test]
fn detail_row_tap_expands_full_untruncated_text_and_collapses_again() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let label = "设备序列号W12";
    let value = "SN-W12-0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefghijklmnopqrstuvwxyz-END-MARKER-FULL-TEXT";

    let _ = detail_row_frame(&ctx, label, value);
    let (out1, exp1, pitch1) = detail_row_frame(&ctx, label, value);
    assert!(!exp1);
    assert!(
        pitch1 >= 48.0,
        "collapsed detail_row row pitch >=48dp, got {pitch1}"
    );
    let mut rows1 = Vec::new();
    for c in &out1.shapes {
        all_galley_rows(&c.shape, value, &mut rows1);
    }
    assert!(
        rows1.iter().all(|r| *r == 1),
        "collapsed value is single-line: {rows1:?}"
    );

    let label_rect = find_text_any(&out1, &[label]).expect("label drawn");
    let tap_pos = pos2(label_rect.right() + 40.0, label_rect.center().y);
    // Tap inside value rect (down + up).
    for events in [
        vec![
            Event::PointerMoved(tap_pos),
            Event::PointerButton {
                pos: tap_pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        vec![
            Event::PointerButton {
                pos: tap_pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
            Event::PointerGone,
        ],
    ] {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(411.0, 891.0))),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default()
                    .frame(controls::page_frame(ui.available_width()))
                    .show(ui, |ui| {
                        let _ = controls::detail_row(ui, label, value);
                    });
            },
        );
        out.textures_delta.clear();
    }

    let (out2, exp2, pitch2) = detail_row_frame(&ctx, label, value);
    assert!(exp2, "tap on detail_row value expands full text");
    assert!(pitch2 > pitch1 + 8.0, "expanded row grows to fit full text");
    let mut rows2 = Vec::new();
    let mut full_rect = None;
    for c in &out2.shapes {
        all_galley_rows(&c.shape, value, &mut rows2);
    }
    fn find_full(sh: &Shape, value: &str, found: &mut Option<Rect>) {
        match sh {
            Shape::Text(t)
                if t.galley.job.text == value && t.galley.rows.len() > 1 && !t.galley.elided =>
            {
                *found = Some(Rect::from_min_size(t.pos, t.galley.size()));
            }
            Shape::Vec(v) => {
                for s in v {
                    find_full(s, value, found);
                }
            }
            _ => {}
        }
    }
    for c in &out2.shapes {
        find_full(&c.shape, value, &mut full_rect);
    }
    assert!(
        rows2.iter().any(|r| *r > 1),
        "expanded full text wraps across lines without truncation: {rows2:?}"
    );
    let full_center = full_rect.expect("multi-line full galley present").center();

    // Tapping the expanded full-text area collapses back.
    for events in [
        vec![
            Event::PointerMoved(full_center),
            Event::PointerButton {
                pos: full_center,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        vec![
            Event::PointerButton {
                pos: full_center,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
            Event::PointerGone,
        ],
    ] {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(411.0, 891.0))),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default()
                    .frame(controls::page_frame(ui.available_width()))
                    .show(ui, |ui| {
                        let _ = controls::detail_row(ui, label, value);
                    });
            },
        );
        out.textures_delta.clear();
    }
    let (_, exp3, _) = detail_row_frame(&ctx, label, value);
    assert!(!exp3, "second tap collapses detail_row back");
}

// ---------------------------------------------------------------------------
// 9. notices_ui card/capsule paint hit areas and layout non-overlap
// ---------------------------------------------------------------------------

fn sample_ui_item(id: u64) -> UiNoticeItem {
    UiNoticeItem {
        id,
        level: UiNoticeLevel::Warning,
        text: "屏幕切换未成功，请重试".to_owned(),
        detail: Some("Raw host chain: screen id out of range (os error 1234)".to_owned()),
        expanded: false,
        action: Some(UiNoticeAction::RetryScreen(2)),
        action_label: "重试切换",
        details_label: "详情",
        collapse_label: "收起",
        close_label: "关闭",
        level_label: "警告",
    }
}

fn sample_clip_model(capsule: bool) -> nu::ClipboardOverlayModel {
    nu::ClipboardOverlayModel {
        capsule,
        title: "剪贴板文件".to_owned(),
        capsule_text: "正在下载 45%".to_owned(),
        offer_summary: Some("远端发来 2 个文件（共 3.2 MB）".to_owned()),
        offer_lines: vec!["a.zip · 2.0 MB".to_owned(), "b.zip · 1.2 MB".to_owned()],
        show_progress: true,
        progress_frac: 0.45,
        progress_text: "正在下载 45% · a.zip".to_owned(),
        message_text: Some("上次拉取完成".to_owned()),
        error_text: None,
        can_download: true,
        active_download: true,
        download_label: "下载",
        dismiss_offer_label: "忽略本次 offer",
        pull_label: "拉取剪贴板",
        minimize_label: "最小化",
        cancel_download_label: "取消下载",
        close_label: "关闭",
        expand_label: "展开剪贴板详情",
        hint_text: "最小化不会取消下载，结果会通过通知送达。",
    }
}

fn run_painted<F>(
    ctx: &egui::Context,
    rect: Rect,
    events: Vec<Event>,
    mut paint: F,
) -> Vec<nu::NoticeUiEvent>
where
    F: FnMut(&mut egui::Ui) -> Vec<nu::NoticeUiEvent>,
{
    let mut out_events = Vec::new();
    for pass_events in [vec![], events] {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 800.0))),
                events: pass_events,
                ..Default::default()
            },
            |ui| {
                out_events = paint(ui);
            },
        );
        out.textures_delta.clear();
        let _ = rect;
    }
    out_events
}

fn click_at_card<F>(ctx: &egui::Context, p: Pos2, mut paint: F) -> Vec<nu::NoticeUiEvent>
where
    F: FnMut(&mut egui::Ui) -> Vec<nu::NoticeUiEvent>,
{
    for _ in 0..2 {
        let _ = run_painted(ctx, Rect::NOTHING, vec![], &mut paint);
    }
    let down = vec![
        Event::PointerMoved(p),
        Event::PointerButton {
            pos: p,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
    ];
    let _ = run_painted(ctx, Rect::NOTHING, down, &mut paint);
    run_painted(
        ctx,
        Rect::NOTHING,
        vec![
            Event::PointerButton {
                pos: p,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
            Event::PointerGone,
        ],
        paint,
    )
}

#[test]
fn notices_ui_card_buttons_have_48dp_hit_rects_and_fire_exact_events() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let item = sample_ui_item(77);
    let h = nu::notice_item_height(&item);
    let rect = Rect::from_min_size(pos2(20.0, 20.0), vec2(380.0, h));

    // Close X center: x_rect = (rect.right()-52, rect.top()+4, 48x48).
    let close_c = pos2(rect.right() - 52.0 + 24.0, rect.top() + 4.0 + 24.0);
    let evs = click_at_card(&ctx, close_c, |ui| nu::paint_notice_card(ui, rect, &item));
    assert_eq!(evs, vec![NoticeUiEvent::Dismiss(77)]);

    // Detail button center: drect = (rect.left()+12, rect.top()+60, 92x48).
    let detail_c = pos2(rect.left() + 12.0 + 46.0, rect.top() + 60.0 + 24.0);
    let evs = click_at_card(&ctx, detail_c, |ui| nu::paint_notice_card(ui, rect, &item));
    assert_eq!(evs, vec![NoticeUiEvent::ToggleDetail(77)]);

    // Action button starts at bx = rect.left()+12+92+8 = rect.left()+112 (width >=88, height 48).
    let act_p = pos2(rect.left() + 112.0 + 30.0, rect.top() + 60.0 + 24.0);
    let evs = click_at_card(&ctx, act_p, |ui| nu::paint_notice_card(ui, rect, &item));
    assert_eq!(
        evs,
        vec![NoticeUiEvent::RunAction(77, UiNoticeAction::RetryScreen(2))]
    );

    // Capsule body click expands, Capsule X click closes view.
    let cmodel = sample_clip_model(true);
    let crect = Rect::from_min_size(pos2(40.0, 500.0), vec2(300.0, 48.0));
    let body_c = pos2(crect.left() + 40.0, crect.center().y);
    for _ in 0..2 {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 800.0))),
                ..Default::default()
            },
            |ui| {
                let _ = nu::paint_clipboard_overlay(ui, crect, &cmodel);
            },
        );
        out.textures_delta.clear();
    }
    let run_clip = |events: Vec<Event>| -> Vec<ClipboardUiEvent> {
        let mut evs = Vec::new();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 800.0))),
                events,
                ..Default::default()
            },
            |ui| evs = nu::paint_clipboard_overlay(ui, crect, &cmodel),
        );
        out.textures_delta.clear();
        evs
    };
    let btn = |pressed: bool, p: Pos2| Event::PointerButton {
        pos: p,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let _ = run_clip(vec![Event::PointerMoved(body_c), btn(true, body_c)]);
    let cevs = run_clip(vec![btn(false, body_c), Event::PointerGone]);
    assert_eq!(cevs, vec![ClipboardUiEvent::ExpandCard]);

    let x_c = pos2(crect.right() - 28.0, crect.top() + 28.0);
    let _ = run_clip(vec![Event::PointerMoved(x_c), btn(true, x_c)]);
    let cevs = run_clip(vec![btn(false, x_c), Event::PointerGone]);
    assert_eq!(cevs, vec![ClipboardUiEvent::CloseCard]);

    // Expanded clipboard card X stays in fixed header (outside ScrollArea) and fires CloseCard.
    let emodel = sample_clip_model(false);
    let erect = Rect::from_min_size(pos2(30.0, 30.0), vec2(360.0, 380.0));
    let ex_c = pos2(erect.right() - 28.0, erect.top() + 28.0);
    for _ in 0..2 {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 800.0))),
                ..Default::default()
            },
            |ui| {
                let _ = nu::paint_clipboard_overlay(ui, erect, &emodel);
            },
        );
        out.textures_delta.clear();
    }
    let run_exp = |events: Vec<Event>| -> Vec<ClipboardUiEvent> {
        let mut evs = Vec::new();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 800.0))),
                events,
                ..Default::default()
            },
            |ui| evs = nu::paint_clipboard_overlay(ui, erect, &emodel),
        );
        out.textures_delta.clear();
        evs
    };
    let _ = run_exp(vec![Event::PointerMoved(ex_c), btn(true, ex_c)]);
    assert_eq!(
        run_exp(vec![btn(false, ex_c), Event::PointerGone]),
        vec![ClipboardUiEvent::CloseCard]
    );
}

#[test]
fn notice_overlay_layout_never_overlaps_across_resolutions_and_keeps_8dp_gap() {
    let items = vec![
        sample_ui_item(1),
        UiNoticeItem {
            id: 2,
            level: UiNoticeLevel::Info,
            text: "后台传输仍在进行，最小化不影响传输进度".to_owned(),
            detail: None,
            action: Some(UiNoticeAction::OpenTransferList),
            action_label: "查看传输",
            ..sample_ui_item(2)
        },
        UiNoticeItem {
            id: 3,
            level: UiNoticeLevel::Error,
            text: "连接已断开".to_owned(),
            detail: None,
            action: None,
            expanded: false,
            ..sample_ui_item(3)
        },
    ];
    let safes = [
        Rect::from_min_size(pos2(0.0, 24.0), vec2(360.0, 640.0)),
        Rect::from_min_size(pos2(0.0, 0.0), vec2(891.0, 360.0)),
        Rect::from_min_size(pos2(0.0, 24.0), vec2(640.0, 300.0)),
        Rect::from_min_size(pos2(24.0, 32.0), vec2(1152.0, 800.0)),
    ];
    for safe in safes {
        let rects = nu::nonviewer_notice_rects(safe, &items);
        assert!(!rects.is_empty());
        assert!(rects.len() <= nu::MAX_VISIBLE);
        for r in &rects {
            assert!(r.left() >= safe.left() - 0.01 && r.right() <= safe.right() + 0.01);
            assert!(r.top() >= safe.top() - 0.01 && r.bottom() <= safe.bottom() + 0.01);
            assert!(r.height() >= 48.0);
        }
        for i in 0..rects.len() {
            for j in (i + 1)..rects.len() {
                assert!(
                    nu::rects_have_min_gap(rects[i], rects[j], nu::GAP - 0.01),
                    "overlap or <8dp gap on safe {safe:?}: {:?} vs {:?}",
                    rects[i],
                    rects[j]
                );
            }
        }
    }
    // Context temp store roundtrip.
    let ctx = egui::Context::default();
    nu::set_notice_overlay_items(&ctx, items.clone());
    assert_eq!(nu::notice_overlay_items(&ctx).len(), items.len());
    nu::set_clipboard_overlay_model(&ctx, Some(sample_clip_model(true)));
    assert!(nu::clipboard_overlay_model(&ctx).is_some_and(|m| m.capsule));
    nu::set_clipboard_overlay_model(&ctx, None);
    nu::set_notice_overlay_items(&ctx, Vec::new());
}
