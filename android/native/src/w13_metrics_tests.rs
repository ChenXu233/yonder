//! W-13 cross-module touch geometry, contrast, FGS notice, haptics, and
//! `background_audio` preference tests. Pure host code, never touches JNI.

use egui::{Pos2, Rect, Shape, Vec2, vec2};

use crate::metrics::{rects_meet_gap, target_meets_minimum};
use crate::ui::{controls, layout, settings, theme};

fn walk_shapes(shape: &Shape, rects: &mut Vec<Rect>, texts: &mut Vec<(String, Rect)>) {
    match shape {
        Shape::Vec(v) => {
            for s in v {
                walk_shapes(s, rects, texts);
            }
        }
        Shape::Rect(r) if r.fill.a() > 0 => rects.push(r.rect),
        Shape::Text(t) => texts.push((
            t.galley.job.text.clone(),
            Rect::from_min_size(t.pos, t.galley.size()),
        )),
        _ => {}
    }
}

fn shapes_summary(out: &egui::FullOutput) -> (Vec<Rect>, Vec<(String, Rect)>) {
    let mut rects = Vec::new();
    let mut texts = Vec::new();
    for clipped in &out.shapes {
        walk_shapes(&clipped.shape, &mut rects, &mut texts);
    }
    (rects, texts)
}

fn rects_at_height(out: &egui::FullOutput, height: f32) -> Vec<Rect> {
    let (rects, _) = shapes_summary(out);
    let mut out_rects: Vec<Rect> = Vec::new();
    for r in rects {
        if (r.height() - height).abs() < 0.05 && !out_rects.iter().any(|u| *u == r) {
            out_rects.push(r);
        }
    }
    out_rects
}

fn assert_min_and_gap(rects: &[Rect], label: &str) {
    for (i, r) in rects.iter().enumerate() {
        assert!(
            target_meets_minimum(r.width(), r.height(), false),
            "{label}[{i}] target {r:?} below 48x48"
        );
        for (j, o) in rects.iter().enumerate().skip(i + 1) {
            assert!(
                rects_meet_gap(
                    r.left(),
                    r.top(),
                    r.right(),
                    r.bottom(),
                    o.left(),
                    o.top(),
                    o.right(),
                    o.bottom(),
                    8.0,
                ),
                "{label} pair {i}/{j} closer than 8dp or overlapping: {r:?} vs {o:?}"
            );
        }
    }
}

fn run_passes(
    ctx: &egui::Context,
    size: Vec2,
    mut f: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        focused: true,
        ..Default::default()
    };
    let mut out = ctx.run_ui(input.clone(), |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        f(ui);
    });
    out.textures_delta.clear();
    out = ctx.run_ui(input, |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        f(ui);
    });
    out.textures_delta.clear();
    out
}

fn new_ctx(size: Vec2) -> egui::Context {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    crate::native_fields::set_lang_en(&ctx, false);
    let _ = run_passes(&ctx, size, |_ui| {});
    ctx
}

fn child_ui_with_width(ui: &mut egui::Ui, width: f32) -> egui::Ui {
    let max_rect = Rect::from_min_size(
        ui.cursor().min,
        vec2(width, ui.available_height().max(2000.0)),
    );
    ui.new_child(
        egui::UiBuilder::new()
            .max_rect(max_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    )
}

#[test]
fn layout_targets_are_48_with_8dp_pitch_and_inside_rail() {
    for (w, h) in [
        (360.0, 640.0),
        (640.0, 360.0),
        (1080.0, 2400.0),
        (320.0, 640.0),
    ] {
        let area = Rect::from_min_size(Pos2::ZERO, vec2(w, h));
        for chrome in [true, false] {
            let l = layout::Layout::new(layout::Input {
                area,
                size: vec2(1920.0, 1080.0),
                chrome,
                tools: 4,
                sheet: None,
                sheet_height: 300.0,
            });
            if let Some(back) = l.back {
                assert!(target_meets_minimum(back.width(), back.height(), false));
            }
            if let Some(rail) = l.rail {
                let tools: Vec<Rect> = (0..4).map(|i| l.tool(i, 4)).collect();
                assert_min_and_gap(&tools, "rail tools");
                for t in &tools {
                    assert!(rail.contains_rect(*t), "tool {t:?} outside rail {rail:?}");
                }
            }
            if let Some(handle) = l.handle {
                assert!(target_meets_minimum(handle.width(), handle.height(), false));
                assert!(area.contains_rect(handle));
            }
        }
    }
}

#[test]
fn all_touch_targets_48_and_gap_8() {
    for (w, h) in [
        (360.0, 640.0),
        (640.0, 360.0),
        (1080.0, 2400.0),
        (320.0, 640.0),
    ] {
        let size = vec2(w, h);
        let inner_w = (w - 32.0).min(360.0).max(140.0);

        // Category tabs (4 tabs, exact drawn rects).
        let ctx = new_ctx(size);
        let out = run_passes(&ctx, size, |ui| {
            let mut child = child_ui_with_width(ui, inner_w);
            let mut cat = settings::Category::Quality;
            settings::category_bar(&mut child, &mut cat);
        });
        let tab_rects = rects_at_height(&out, 48.0);
        assert_eq!(tab_rects.len(), 4, "expected 4 category tabs at {w}x{h}");
        assert_min_and_gap(&tab_rects, "category tabs");

        // Segmented controls including wrapped narrow layout.
        for avail in [inner_w, 200.0] {
            let ctx = new_ctx(size);
            let out = run_passes(&ctx, size, |ui| {
                let mut child = child_ui_with_width(ui, avail);
                child.spacing_mut().item_spacing = vec2(8.0, 8.0);
                let opts = vec![
                    (0, "自动".to_owned()),
                    (1, "流畅".to_owned()),
                    (2, "标清".to_owned()),
                    (3, "高清".to_owned()),
                    (4, "原画".to_owned()),
                ];
                controls::segmented(&mut child, &opts, 1);
            });
            let seg_rects = rects_at_height(&out, 48.0);
            assert_eq!(seg_rects.len(), 5);
            assert_min_and_gap(&seg_rects, "segmented options");
        }

        // Primary submit, back button and icon button (Response.rect).
        let ctx = new_ctx(size);
        let mut rects = Vec::new();
        run_passes(&ctx, size, |ui| {
            if rects.is_empty() {
                let mut child = child_ui_with_width(ui, inner_w);
                child.spacing_mut().item_spacing = vec2(8.0, 8.0);
                rects.push(controls::submit_row(&mut child, "连接", false, true).rect);
                rects.push(controls::back_button(&mut child, "返回").rect);
                rects.push(
                    controls::icon_button(&mut child, crate::ui::icons::Icon::Refresh, "刷新").rect,
                );
            }
        });
        assert_eq!(rects.len(), 3);
        assert_min_and_gap(&rects, "submit/back/icon");

        // List-row widgets (menu_row / switch_row): plan rule exempts full-width
        // list rows from 8dp inter-row spacing, but every row stays >=48 tall
        // and rows never overlap each other.
        let ctx = new_ctx(size);
        let mut row_rects = Vec::new();
        run_passes(&ctx, size, |ui| {
            if row_rects.is_empty() {
                let mut child = child_ui_with_width(ui, inner_w);
                child.spacing_mut().item_spacing.y = 0.0;
                let mut on = true;
                for i in 0..3 {
                    row_rects.push(
                        settings::menu_row(&mut child, "菜单行", "详情", Some(true), true, true)
                            .rect,
                    );
                    row_rects.push(
                        settings::switch_row(&mut child, "开关行", "提示文字", &mut on, true).rect,
                    );
                    let _ = i;
                }
            }
        });
        assert_eq!(row_rects.len(), 6);
        for r in &row_rects {
            assert!(target_meets_minimum(r.width(), r.height(), false));
        }
        for i in 0..row_rects.len() {
            for j in (i + 1)..row_rects.len() {
                assert_eq!(row_rects[i].intersect(row_rects[j]).area(), 0.0);
            }
        }

        // Devices header refresh/logout buttons (fixed 48dp height, 8dp spacing).
        for refreshing in [false, true] {
            let ctx = new_ctx(size);
            let mut hdr = crate::ui::devices::ListAction::default();
            run_passes(&ctx, size, |ui| {
                if hdr.refresh_rect.is_none() {
                    let mut child = child_ui_with_width(ui, inner_w);
                    hdr = crate::ui::devices::header(&mut child, 3, true, refreshing, "");
                }
            });
            let rr = hdr.refresh_rect.expect("refresh rect");
            let lr = hdr.logout_rect.expect("logout rect");
            assert!(
                target_meets_minimum(rr.width(), rr.height(), false),
                "refresh {rr:?}"
            );
            assert!(
                target_meets_minimum(lr.width(), lr.height(), false),
                "logout {lr:?}"
            );
            assert!(
                rects_meet_gap(
                    rr.left(),
                    rr.top(),
                    rr.right(),
                    rr.bottom(),
                    lr.left(),
                    lr.top(),
                    lr.right(),
                    lr.bottom(),
                    8.0,
                ),
                "header buttons too close: {rr:?} vs {lr:?}"
            );
        }
    }
}

// Minimal StreamControlHandle + AnnotationTool factory for toolbar geometry
// (mirrors `annotation_ui` unit-test session setup without requiring tokio).
fn make_annotation_tool() -> (
    crate::annotation::AnnotationTool,
    tokio::sync::mpsc::UnboundedReceiver<
        farwing_client_core::features::stream_control::controller::handle::OutgoingControlMessage,
    >,
) {
    use farwing_client_core::diagnostics::performance::PerformanceMonitor;
    use farwing_client_core::features::stream_control::controller::handle::{
        ControlEndpoints, StreamControlHandle,
    };
    use farwing_client_core::media::{ConnectionMediaOptions, LocalDisplayInfo};
    use farwing_client_core::protocol::peer::{self, channel, feature};

    let profile = ConnectionMediaOptions::default()
        .resolve(LocalDisplayInfo::FALLBACK)
        .expect("profile");
    let (handle, outgoing, _replies) = StreamControlHandle::new(
        profile,
        PerformanceMonitor::new(""),
        ControlEndpoints::watching(),
        peer::hello(&[]),
    );
    handle.set_data_channel_open(channel::CONTROL, true);
    handle.set_data_channel_open(channel::SESSION, true);
    handle.set_transport_connected(true);
    handle
        .handle_protocol_message(&peer::hello_response(
            &peer::hello(&[feature::ANNOTATION]),
            7,
        ))
        .expect("hello response");
    let tool = crate::annotation::AnnotationTool::new(handle);
    let _ = tool.set_enabled(true);
    (tool, outgoing)
}

#[test]
fn annotation_toolbar_swatch_geometry_checkmarks_and_color_name() {
    let (tool, _outgoing) = make_annotation_tool();
    for (w, h) in [
        (360.0, 640.0),
        (640.0, 360.0),
        (1080.0, 2400.0),
        (320.0, 640.0),
    ] {
        for lang_en in [false, true] {
            let ctx = new_ctx(vec2(w, h));
            crate::native_fields::set_lang_en(&ctx, lang_en);
            let out = run_passes(&ctx, vec2(w, h), |ui| {
                let _ = crate::annotation_ui::paint_draw_toolbar(ui, &tool);
            });
            let btn_rects = rects_at_height(&out, 48.0);
            // 6 swatches + 3 widths + 5 modes + undo/redo/clear/exit = 20.
            let expected_n = if tool.snapshot().error.is_some() {
                19
            } else {
                18
            };
            assert_eq!(
                btn_rects.len(),
                expected_n,
                "toolbar button count at {w}x{h}"
            );
            assert_min_and_gap(&btn_rects, "annotation toolbar");

            let (_all_rects, texts) = shapes_summary(&out);
            let needle = if lang_en {
                "Color: "
            } else {
                "当前颜色："
            };
            assert!(
                texts.iter().any(|(t, _)| t.contains(needle)),
                "visible color name {needle} missing: {texts:?}"
            );

            // Six swatch fills match ANNOTATION_SWATCHES and each has a >=4.5 checkmark.
            let mut swatch_fills = Vec::new();
            fn find_swatches(shape: &Shape, out_v: &mut Vec<([u8; 3], Rect)>) {
                match shape {
                    Shape::Vec(v) => {
                        for s in v {
                            find_swatches(s, out_v);
                        }
                    }
                    Shape::Rect(r) if (r.rect.height() - 48.0).abs() < 0.05 => {
                        let c = r.fill;
                        out_v.push(([c.r(), c.g(), c.b()], r.rect));
                    }
                    _ => {}
                }
            }
            for clipped in &out.shapes {
                find_swatches(&clipped.shape, &mut swatch_fills);
            }
            for rgb in crate::contrast::ANNOTATION_SWATCHES {
                assert!(
                    swatch_fills.iter().any(|(f, _)| *f == rgb),
                    "swatch fill {rgb:?} not found"
                );
                let mark = crate::contrast::annotation_check_mark(rgb);
                assert!(crate::contrast::meets_text_aa(mark, rgb));
            }
        }
    }
}

#[test]
fn annotation_window_anchor_uses_bottom_safe_margin() {
    let src = include_str!("pages.rs");
    assert!(src.contains("self.overlay_bridge.insets.bottom_chrome_margin(false)"));
    assert!(src.contains("egui::vec2(0.0, -bottom_margin.max(8.0))"));
    assert!(src.contains("yonder-annotation-toolbar"));
}

#[test]
fn background_audio_default_roundtrip_and_save_chain() {
    use crate::prefs::{Preferences, Store, tempdir};

    let dir = tempdir::Dir::new();
    let store = Store::new(dir.path());
    let p0 = Preferences::default();
    assert!(
        !p0.background_audio,
        "background_audio must default to false"
    );
    let from_empty: Preferences = serde_json::from_str("{}").expect("empty json prefs");
    assert!(
        !from_empty.background_audio,
        "missing field defaults to false"
    );

    let mut p1 = p0.clone();
    p1.background_audio = true;
    p1.audio_muted = true;
    p1.audio_volume = 88;
    store.save(&p1).expect("save prefs");
    let loaded = store.load();
    assert!(loaded.background_audio, "background_audio=true persisted");
    assert!(loaded.audio_muted && loaded.audio_volume == 88);
    p1.background_audio = false;
    store.save(&p1).expect("save prefs false");
    assert!(
        !store.load().background_audio,
        "background_audio=false persisted"
    );

    // pages.rs save chain (`anything` merge) includes background_audio & gesture_haptics.
    let pages_src = include_str!("pages.rs");
    assert!(pages_src.contains("next_prefs.background_audio = background_audio_draft;"));
    assert!(pages_src.contains("next_prefs.background_audio != self.preferences.background_audio"));
    assert!(pages_src.contains("next_prefs.gesture_haptics != self.preferences.gesture_haptics"));
}

#[test]
fn fgs_outcomes_map_to_notice_queue_keys_codes_and_actions() {
    use std::time::{Duration, Instant};

    use crate::notices::{NoticeAction, NoticeCode, NoticeLevel, NoticeQueue, TextLang};
    use crate::transfer_fg::{
        FG_BUDGET_KEY, FG_UNAVAILABLE_KEY, NOTIF_PERM_OPTIONAL_KEY, TransferFgController,
        TransferFgInput, apply_outcome_to_notices,
    };

    // Drive real controller failures -> NoticeQueue sync_condition lifecycle.
    struct FailBackend(bool);
    impl crate::transfer_fg::TransferFgBackend for FailBackend {
        fn set_channel_name(&mut self, _n: &str) {}
        fn start(&mut self, _t: &str, _b: &str, _p: i32, _m: i32) -> bool {
            self.0
        }
        fn update(&mut self, _t: &str, _b: &str, _p: i32, _m: i32) -> bool {
            self.0
        }
        fn stop(&mut self) -> bool {
            true
        }
    }
    let inp = TransferFgInput {
        has_active_tasks: true,
        active_count: 2,
        progress: 1,
        max: 10,
        in_foreground: true,
        session_gen: 3,
        notifications_permission_needed: false,
        zh: true,
    };
    let mut c = TransferFgController::new();
    let mut q = NoticeQueue::default();
    let t0 = Instant::now();
    let o_fail = c.step(0, &inp, &mut FailBackend(false));
    assert!(o_fail.fg_unavailable_active);
    apply_outcome_to_notices(&o_fail, &mut q, 3, t0);
    let n1 = q
        .get_key(FG_UNAVAILABLE_KEY)
        .expect("fg-unavailable notice");
    assert_eq!(n1.code, NoticeCode::TransferFgUnavailable);
    assert_eq!(n1.level, NoticeLevel::Warning);
    assert_eq!(n1.action, Some(NoticeAction::OpenTransferList));
    let id1 = n1.id;
    // Repeated active outcome updates in place (no stacking, same id).
    apply_outcome_to_notices(&o_fail, &mut q, 3, t0 + Duration::from_secs(1));
    assert_eq!(
        q.items()
            .iter()
            .filter(|n| n.key == FG_UNAVAILABLE_KEY)
            .count(),
        1
    );
    assert_eq!(q.get_key(FG_UNAVAILABLE_KEY).map(|n| n.id), Some(id1));

    // Recovery clears the notice immediately.
    let o_ok = c.step(1500, &inp, &mut FailBackend(true));
    assert!(!o_ok.fg_unavailable_active);
    apply_outcome_to_notices(&o_ok, &mut q, 3, t0 + Duration::from_secs(2));
    assert!(q.get_key(FG_UNAVAILABLE_KEY).is_none());

    // Budget exhaustion maps to TransferTimeoutWarning with OpenTransferList.
    let c_budget_out = crate::transfer_fg::TransferFgOutcome {
        fg_unavailable_active: false,
        budget_stopped: true,
        show_notif_perm_hint: false,
    };
    apply_outcome_to_notices(&c_budget_out, &mut q, 3, t0);
    apply_outcome_to_notices(&c_budget_out, &mut q, 3, t0 + Duration::from_secs(1));
    let b = q.get_key(FG_BUDGET_KEY).expect("budget notice");
    assert_eq!(b.code, NoticeCode::TransferTimeoutWarning);
    assert_eq!(b.level, NoticeLevel::Warning);
    assert_eq!(b.action, Some(NoticeAction::OpenTransferList));
    assert_eq!(
        q.items().iter().filter(|n| n.key == FG_BUDGET_KEY).count(),
        1
    );

    // Notification-permission optional hint: Info, RequestNotifications, non-blocking text.
    let hint_out = crate::transfer_fg::TransferFgOutcome {
        show_notif_perm_hint: true,
        ..Default::default()
    };
    apply_outcome_to_notices(&hint_out, &mut q, 3, t0);
    let h = q.get_key(NOTIF_PERM_OPTIONAL_KEY).expect("notif perm hint");
    assert_eq!(h.code, NoticeCode::NotificationPermOptional);
    assert_eq!(h.level, NoticeLevel::Info);
    assert_eq!(h.action, Some(NoticeAction::RequestNotifications));
    let items_zh = crate::build_notice_items(&q, TextLang::Zh);
    let hi = items_zh
        .iter()
        .find(|it| it.text.contains("不影响传输"))
        .expect("zh optional notice text");
    assert_eq!(
        hi.action,
        Some(crate::ui::notices_ui::UiNoticeAction::RequestNotifications)
    );

    // Clicking RequestNotifications dismisses both the permission notice and optional hint.
    let mut app = ControllerApp::load(None);
    app.pending_link = None;
    for key in ["notification-perm", NOTIF_PERM_OPTIONAL_KEY] {
        app.notices.upsert_at(
            Instant::now(),
            key,
            NoticeLevel::Info,
            NoticeCode::NotificationPermOptional,
            None,
            None,
            false,
            app.session_generation,
            Some(NoticeAction::RequestNotifications),
        );
    }
    app.execute_notice_action(NoticeAction::RequestNotifications);
    assert!(app.notices.get_key("notification-perm").is_none());
    assert!(app.notices.get_key(NOTIF_PERM_OPTIONAL_KEY).is_none());
}

use crate::ControllerApp;

#[test]
fn controller_close_session_stops_fgs_state_and_clears_audio_bg_flag() {
    let mut app = ControllerApp::load(None);
    app.pending_link = None;
    app.transfer_fg.service_running = true;
    app.audio_bg_suspended = true;
    app.audio.suspend_playback();
    app.close_session();
    assert!(!app.transfer_fg.service_running, "close_session stops FGS");
    assert!(!app.audio_bg_suspended);
    assert!(
        app.notices
            .get_key(crate::transfer_fg::FG_UNAVAILABLE_KEY)
            .is_none()
    );
    assert!(app.audio.settings().volume > 0);

    // Host poll hooks are safe no-ops on JNI.
    app.window_focused = false;
    app.preferences.background_audio = false;
    app.poll_audio_power();
    app.poll_transfer_fg();
    assert!(!app.transfer_fg.service_running);
}

#[test]
fn haptics_call_sites_and_flags_source_guards() {
    let trackpad_src = include_str!("ui/trackpad.rs");
    let direct_src = include_str!("ui/direct_touch.rs");
    assert_eq!(
        trackpad_src.matches("haptics.push").count() + direct_src.matches("haptics.push").count(),
        4,
        "only the 4 discrete threshold/lock haptic edges remain"
    );
    let arm_start = trackpad_src
        .find("MultiKind::Scroll => {")
        .expect("Scroll arm");
    let rest = &trackpad_src[arm_start..];
    let arm_end = rest[20..]
        .find("\n                MultiKind::")
        .map(|i| arm_start + 20 + i)
        .unwrap_or(trackpad_src.len());
    let arm = &trackpad_src[arm_start..arm_end];
    assert!(
        !arm.contains("haptics.push"),
        "continuous scroll must not vibrate"
    );

    let hap_src = include_str!("haptics.rs");
    let code = hap_src.split("#[cfg(test)]").next().unwrap_or(hap_src);
    assert!(code.contains("jni_sig!(\"(II)Z\")"));
    assert!(!code.contains("FLAG_IGNORE"));
    assert!(code.contains("isHapticFeedbackEnabled"));
    assert!(code.contains("haptic_feedback_enabled"));
    assert!(code.contains("JValue::Int(code), JValue::Int(0)"));

    // Root drains switch toggles and syncs app gate each frame.
    let lib_src = include_str!("lib.rs");
    assert!(lib_src.contains("set_app_enabled(self.preferences.gesture_haptics)"));
    assert!(lib_src.contains("take_switch_toggles(&ctx)"));
    assert!(lib_src.contains("Haptic::ToggleOn"));
    assert!(lib_src.contains("Haptic::ToggleOff"));
}
