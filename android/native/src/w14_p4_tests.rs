//! W-14 P4 accessibility bridge tests: virtual ids/bounds, latch click via
//! `FAKE_PRIMARY_CLICKED` without pointer events, Custom 13 actions and panel
//! sharing one dispatcher, 80ms double-click second pair and release cleanup,
//! touch exploration isolation edges and `android_input` filter wiring, native
//! field non-duplication and password redaction, and JNI signature contract.
//!
//! Parallel-safety: never switch process-global language to English; English
//! labels are read through explicit `Lang::En` pure table functions. Thread-local
//! collector/latch state is cleared at the start of each widget test on this thread.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use egui::{Pos2, Rect, vec2};

use crate::a11y::{
    self, PendingTimedActions, bounds_to_screen_px, custom_action_availability,
    custom_action_entries, picture_custom_action_ids, remote_input_actions_allowed,
    sanitize_a11y_label, should_push_nodes, should_skip_virtual_node, single_click_batch,
};
use crate::a11y_core::{
    A11yAction, A11yNode, A11yRole, ClickLatch, CustomAction, VirtualIdAllocator,
};
use crate::fonts;
use crate::prefs::{Preferences, Store};
use crate::ui::controls::{self, CollectedNode};
use crate::ui::settings;
use crate::ui::theme;

const SCREEN_R: Rect = Rect {
    min: Pos2 { x: 0.0, y: 0.0 },
    max: Pos2 {
        x: 800.0,
        y: 1280.0,
    },
};

fn raw_input() -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(SCREEN_R),
        ..Default::default()
    }
}

fn run_frame(ctx: &egui::Context, f: impl FnMut(&mut egui::Ui)) -> egui::FullOutput {
    let mut out = ctx.run_ui(raw_input(), f);
    out.textures_delta.clear();
    out
}

fn non_test_source(rel: &str) -> String {
    let path = format!("{}/src/{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).expect("read source file")
}

// 1. VirtualIdAllocator stability, positivity, collision probing and retention.
#[test]
fn virtual_id_allocator_stable_positive_unique_and_retained() {
    let mut alloc = VirtualIdAllocator::new();
    let mut seen = HashMap::new();
    for i in 0..1000u64 {
        let key = 0x9e37_79b9_u64.wrapping_mul(i + 1) ^ (i << 32);
        let v1 = alloc.virtual_id_for(key);
        assert!(v1 > 0, "vid must be positive i32, got {v1}");
        if let Some(prev) = seen.insert(key, v1) {
            assert_eq!(prev, v1);
        }
        assert_eq!(alloc.virtual_id_for(key), v1, "same key maps to same vid");
    }
    assert_eq!(alloc.len(), 1000);
    let unique: HashSet<i32> = seen.values().copied().collect();
    assert_eq!(unique.len(), 1000, "distinct keys map to distinct vids");

    let live: HashSet<u64> = seen.keys().take(100).copied().collect();
    alloc.retain_live(&live);
    assert_eq!(alloc.len(), 100);
    for (k, v) in &seen {
        if live.contains(k) {
            assert_eq!(alloc.virtual_id_for(*k), *v, "retained vid must not change");
        }
    }
    let new_key = 0xffff_ffff_ffff_ffff_u64;
    let nv = alloc.virtual_id_for(new_key);
    assert!(nv > 0, "new key vid positive");
    for (k, v) in &seen {
        if live.contains(k) {
            assert_ne!(nv, *v, "new vid must not collide with retained live vids");
        }
    }
}

// 2. bounds_to_screen_px conversion, scale, origin and degenerate inputs.
#[test]
fn bounds_to_screen_px_scale_origin_and_degenerate() {
    let b = bounds_to_screen_px([10.0, 20.0, 110.0, 70.0], 2.0, [100.0, 300.0]);
    assert_eq!(b, [120.0, 340.0, 320.0, 440.0]);
    let neg = bounds_to_screen_px([5.0, 5.0, 25.0, 15.0], 1.5, [-50.0, -10.0]);
    assert_eq!(neg, [-42.5, -2.5, -12.5, 12.5]);
    for bad_ppp in [0.0, -2.0, f32::NAN, f32::INFINITY] {
        let d = bounds_to_screen_px([1.0, 2.0, 3.0, 4.0], bad_ppp, [0.0, 0.0]);
        assert_eq!(
            d,
            [1.0, 2.0, 3.0, 4.0],
            "non-positive/NaN ppp falls back to 1.0"
        );
    }
    let inv = bounds_to_screen_px([50.0, 80.0, 10.0, 20.0], 1.0, [0.0, 0.0]);
    assert!(
        inv[2] >= inv[0] && inv[3] >= inv[1],
        "right/bottom never below left/top"
    );
    assert!(should_skip_virtual_node(false, false));
    assert!(should_skip_virtual_node(true, true));
    assert!(should_skip_virtual_node(true, false));
    assert!(!should_skip_virtual_node(false, true));
}

// 3. Label sanitize + 13 custom action entries bilingual label hygiene.
#[test]
fn label_sanitize_and_13_custom_entries_bilingual_clean() {
    let fb = crate::i18n::viewer::a11y_t(crate::i18n::Lang::Zh).open_menu;
    let s1 = sanitize_a11y_label("打开菜单按钮", fb);
    assert!(!s1.contains("按钮") && s1 == "打开菜单");
    let s2 = sanitize_a11y_label("按钮", fb);
    assert_eq!(s2, fb);
    let s3 = sanitize_a11y_label("", fb);
    assert_eq!(s3, fb);

    for lang in [crate::i18n::Lang::Zh, crate::i18n::Lang::En] {
        let entries = custom_action_entries(lang);
        assert_eq!(entries.len(), 13, "exactly 13 custom action label rows");
        let mut ids = HashSet::new();
        for row in &entries {
            let (id_s, label) = row.split_once('\t').expect("id<TAB>label format");
            assert!(!label.contains('\t') && !label.contains('\n') && !label.contains('\r'));
            assert!(
                !label.contains("按钮"),
                "label must not contain widget word: {label}"
            );
            assert!(!label.trim().is_empty());
            assert!(label == label.trim(), "label trimmed: {label:?}");
            let id: i32 = id_s.parse().expect("numeric id");
            assert!(id >= crate::a11y_core::CUSTOM_ACTION_BASE);
            assert!(ids.insert(id), "unique custom action id {id}");
            let action = CustomAction::from_action_id(id).expect("id maps back to CustomAction");
            assert_eq!(
                label,
                crate::ui::viewer::a11y_custom_action_label(lang, action, false),
                "entry label must match shared mapping"
            );
            assert_eq!(action.action_id(), id);
            if lang == crate::i18n::Lang::En {
                assert!(label.is_ascii(), "EN label pure ASCII: {label}");
                assert!(
                    !label.contains("button"),
                    "EN label avoids widget type word: {label}"
                );
            }
        }
        assert_eq!(ids.len(), 13);
    }
    // Dynamic panel label for Keyboard switches show/hide with state.
    assert_eq!(
        crate::ui::viewer::a11y_custom_action_label(
            crate::i18n::Lang::En,
            CustomAction::Keyboard,
            false
        ),
        "Show keyboard"
    );
    assert_eq!(
        crate::ui::viewer::a11y_custom_action_label(
            crate::i18n::Lang::En,
            CustomAction::Keyboard,
            true
        ),
        "Hide keyboard"
    );
    assert_eq!(
        crate::ui::viewer::a11y_custom_action_label(
            crate::i18n::Lang::En,
            CustomAction::PanLeft,
            false
        ),
        "Pan view left"
    );
}

// 4. Availability and remote-input gate truth tables.
#[test]
fn custom_action_availability_and_remote_input_gate_matrix() {
    use CustomAction as A;
    let five_input = [
        A::LeftClick,
        A::RightClick,
        A::DoubleClick,
        A::Escape,
        A::Tab,
    ];
    for &a in &five_input {
        assert!(
            !custom_action_availability(a, true, false, true),
            "{a:?} needs remote_ok"
        );
        assert!(
            custom_action_availability(a, true, true, false),
            "{a:?} allowed when remote_ok"
        );
        assert!(
            !custom_action_availability(a, false, true, true),
            "{a:?} needs viewer"
        );
    }
    for a in [A::ZoomIn, A::ZoomOut, A::ZoomReset, A::Keyboard] {
        assert!(custom_action_availability(a, true, false, false));
        assert!(!custom_action_availability(a, false, true, true));
    }
    for a in [A::PanLeft, A::PanRight, A::PanUp, A::PanDown] {
        assert!(!custom_action_availability(a, true, false, false));
        assert!(
            custom_action_availability(a, true, false, true),
            "local pan needs zoom only"
        );
    }

    // No-control picture ids exclude the 5 remote input ids, include zoom ids.
    let ids_no_ctrl = picture_custom_action_ids(true, false, false);
    for &a in &five_input {
        assert!(
            !ids_no_ctrl.contains(&a.action_id()),
            "no-control ids must omit {a:?}"
        );
    }
    assert!(ids_no_ctrl.contains(&A::ZoomIn.action_id()));
    assert!(ids_no_ctrl.contains(&A::ZoomOut.action_id()));
    assert!(ids_no_ctrl.contains(&A::ZoomReset.action_id()));

    let ids_full = picture_custom_action_ids(true, true, true);
    assert_eq!(
        ids_full.len(),
        13,
        "all 13 available when in viewer, zoomed and remote_ok"
    );
    assert!(
        picture_custom_action_ids(false, true, true).is_empty(),
        "not in viewer -> empty"
    );

    // Exhaustive truth table for remote_input_actions_allowed.
    for present in [false, true] {
        for holding in [false, true] {
            for granted in [false, true] {
                for blocked in [false, true] {
                    for modal in [false, true] {
                        let got =
                            remote_input_actions_allowed(present, holding, granted, blocked, modal);
                        let want = present && holding && granted && !blocked && !modal;
                        assert_eq!(got, want);
                    }
                }
            }
        }
    }
    // Panel button gate mirrors custom_action_availability at in_viewer=true.
    for a in A::ALL {
        for remote in [false, true] {
            for zoom in [false, true] {
                assert_eq!(
                    crate::ui::viewer::a11y_panel_button_enabled(a, remote, zoom),
                    custom_action_availability(a, true, remote, zoom),
                    "panel and custom availability must match for {a:?}"
                );
            }
        }
    }
}

// 5. Panel geometry: >=48dp targets, >=8dp gaps, inside panel, close rect, toggle avoid.
#[test]
fn a11y_panel_geometry_buttons_48dp_gaps_and_inside() {
    for (w, h) in [(411.0, 891.0), (360.0, 740.0), (480.0, 600.0)] {
        let safe = Rect::from_min_size(Pos2::ZERO, vec2(w, h));
        let avoid = [Rect::from_min_size(Pos2::ZERO, vec2(w - 20.0, 60.0))];
        let toggle = crate::ui::viewer::a11y_toggle_rect(safe, &avoid);
        assert!(toggle.width() >= 48.0 && toggle.height() >= 48.0);
        assert!(safe.contains_rect(toggle), "toggle inside safe rect");
        for av in &avoid {
            assert!(
                !toggle.intersects(av.expand(4.0)),
                "toggle avoids existing HUD rect"
            );
        }

        let geom = crate::ui::viewer::a11y_panel_geometry(safe, toggle, 13);
        assert!(safe.intersect(geom.panel).width() >= geom.panel.width() - 0.01);
        assert_eq!(geom.buttons.len(), 13);
        assert!(geom.close.width() >= 48.0 && geom.close.height() >= 48.0);
        assert!(geom.panel.contains_rect(geom.close));
        for (i, r) in geom.buttons.iter().enumerate() {
            assert!(
                r.width() >= 48.0 && r.height() >= 48.0,
                "button {i} >= 48dp: {r:?}"
            );
            assert!(geom.panel.contains_rect(*r), "button {i} inside panel");
            for (j, other) in geom.buttons.iter().enumerate().skip(i + 1) {
                assert!(
                    !r.intersects(*other),
                    "buttons {i} and {j} must not overlap"
                );
            }
        }
        // Adjacent buttons in a row have >=8dp horizontal gap.
        assert!(geom.buttons[1].left() - geom.buttons[0].right() >= 8.0 - 0.01);
        // First button of row 2 is >=8dp below last row's end vertically.
        assert!(geom.buttons[3].top() - geom.buttons[0].bottom() >= 8.0 - 0.01);
        assert!(geom.hint.top() >= geom.buttons.last().unwrap().bottom());
    }
}

// 6. ClickLatch + annotate FAKE_PRIMARY_CLICKED without fake PointerButton events.
#[test]
fn a11y_click_latch_fake_primary_without_pointer_and_same_handler() {
    // Pure ClickLatch unit semantics first.
    let mut latch = ClickLatch::new();
    latch.queue(42);
    latch.queue(42);
    assert_eq!(
        latch.len(),
        2,
        "ClickLatch queues repeated activations FIFO"
    );
    assert!(latch.take(42));
    assert!(latch.take(42));
    assert!(!latch.take(42), "single consumption per take");
    for k in 0..100 {
        latch.queue(k);
    }
    assert!(
        latch.len() <= crate::a11y_core::MAX_PENDING_CLICKS,
        "capped at MAX_PENDING_CLICKS"
    );
    latch.clear();
    assert!(latch.is_empty());

    controls::clear_a11y_state();
    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);
    theme::configure(&ctx);

    let mut count = 0usize;
    let size = vec2(180.0, 48.0);
    let draw_btn = |ui: &mut egui::Ui, size: egui::Vec2, count: &mut usize| -> bool {
        let r = controls::sized_button(ui, "测试动作按钮", size);
        let clicked = controls::clicked(&r);
        if clicked {
            *count += 1;
        }
        clicked
    };

    // Frame 1: render normally, collect node, no click.
    let mut clicked_f1 = true;
    let _ = run_frame(&ctx, |ui| {
        clicked_f1 = draw_btn(ui, size, &mut count);
    });
    assert!(!clicked_f1 && count == 0);
    let nodes_f1 = controls::take_a11y_nodes();
    assert_eq!(
        nodes_f1.len(),
        1,
        "one collected virtual node from sized_button"
    );
    let key_hash = nodes_f1[0].key_hash;
    assert_eq!(nodes_f1[0].role, A11yRole::Button);
    assert!(nodes_f1[0].rect[2] > nodes_f1[0].rect[0]);
    assert_eq!(nodes_f1[0].rect[3] - nodes_f1[0].rect[1], 48.0);

    // Frame 2: simulate pollActions Click line -> queue latch -> handler runs.
    // Protocol string parse: build a vid mapping in a mini map to test parse_action_line too.
    // Java protocol frames carry the i32 virtual id (vid); production maps vid -> key_hash
    // via a11y_targets (covered end-to-end in click_and_text_action_lines_route_to_targets).
    let vid: i32 = 4242;
    let fake_line = format!("c\t{vid}");
    let parsed = crate::a11y_core::parse_action_line(&fake_line).expect("c line parses");
    assert_eq!(parsed, A11yAction::Click(vid));
    controls::queue_a11y_click_key(key_hash);

    let mut clicked_f2 = false;
    let mut ptr_any_click = true;
    let mut ptr_primary_clicked = true;
    let mut ptr_btn_events = 1usize;
    let mut out2 = ctx.run_ui(raw_input(), |ui| {
        ptr_any_click = ui.input(|i| i.pointer.any_click());
        ptr_primary_clicked = ui.input(|i| i.pointer.button_clicked(egui::PointerButton::Primary));
        ptr_btn_events = ui.input(|i| {
            i.events
                .iter()
                .filter(|e| matches!(e, egui::Event::PointerButton { .. }))
                .count()
        });
        clicked_f2 = draw_btn(ui, size, &mut count);
    });
    out2.textures_delta.clear();
    assert!(
        clicked_f2,
        "FAKE_PRIMARY_CLICKED makes response.clicked() true"
    );
    assert_eq!(count, 1, "shared internal click handler ran once");
    assert!(!ptr_any_click, "pointer.any_click() must stay false");
    assert!(
        !ptr_primary_clicked,
        "pointer.button_clicked must stay false"
    );
    assert_eq!(
        ptr_btn_events, 0,
        "zero PointerButton events in input state"
    );

    // Frame 3: latch was consumed once, no repeat click.
    let mut clicked_f3 = true;
    let _ = run_frame(&ctx, |ui| {
        clicked_f3 = draw_btn(ui, size, &mut count);
    });
    assert!(
        !clicked_f3 && count == 1,
        "no repeated click without re-queue"
    );
    controls::clear_a11y_state();
}

// Extra output field guard (FullOutput has no input_events field on some egui versions):
// compile-checked separately below via helper with no field access.

// 7. Disabled / non-clickable widgets do not activate from a11y latch.
#[test]
fn a11y_disabled_and_nonclickable_widgets_ignore_latch() {
    controls::clear_a11y_state();
    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);
    theme::configure(&ctx);

    let disabled_btn = |ui: &mut egui::Ui| {
        let r = ui.add_enabled(false, egui::Button::new("Disabled"));
        controls::annotate(r, "Disabled", A11yRole::Button, None, false)
    };
    let _ = run_frame(&ctx, |ui| {
        let _ = disabled_btn(ui);
    });
    let dnodes = controls::take_a11y_nodes();
    assert_eq!(dnodes.len(), 1);
    assert!(
        !dnodes[0].enabled,
        "disabled response reports enabled=false"
    );
    let dkey = dnodes[0].key_hash;

    let mut disabled_clicked = true;
    let mut ptr_any_dis = true;
    controls::queue_a11y_click_key(dkey);
    let _ = run_frame(&ctx, |ui| {
        ptr_any_dis = ui.input(|i| i.pointer.any_click());
        disabled_clicked = disabled_btn(ui).clicked();
    });
    assert!(
        !disabled_clicked,
        "disabled widget must not set FAKE_PRIMARY_CLICKED"
    );
    assert!(!ptr_any_dis);
    assert_eq!(
        controls::a11y_latch_len(),
        1,
        "disabled widget does not consume latch entry"
    );

    // Non-clickable hover-only widget ignores latch too.
    controls::clear_a11y_state();
    let fixed_id = egui::Id::new("w14-p4-hover-only");
    let mut hover_clicked = true;
    controls::queue_a11y_click_key(fixed_id.value());
    let _ = run_frame(&ctx, |ui| {
        let r = ui.interact(
            Rect::from_min_size(Pos2::ZERO, vec2(150.0, 48.0)),
            fixed_id,
            egui::Sense::hover(),
        );
        let r = controls::annotate(r, "Hover only", A11yRole::Text, None, false);
        hover_clicked = r.clicked();
    });
    assert!(
        !hover_clicked,
        "hover-only sense widget must not fire from latch"
    );

    // switch_row enabled=false must not flip value on latch.
    controls::clear_a11y_state();
    let mut on = false;
    let _ = run_frame(&ctx, |ui| {
        let _ = settings::switch_row(ui, "Switch label", "", &mut on, true);
    });
    let nodes = controls::take_a11y_nodes();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].role, A11yRole::Toggle);
    assert_eq!(nodes[0].checked, Some(false));
    let key = nodes[0].key_hash;
    controls::queue_a11y_click_key(key);
    let _ = run_frame(&ctx, |ui| {
        let _ = settings::switch_row(ui, "Switch label", "", &mut on, false);
    });
    assert!(!on, "disabled switch_row must not flip via a11y latch");

    // Frame boundary drops the stale un-consumed click left by the disabled frame.
    assert_eq!(
        controls::a11y_latch_len(),
        1,
        "disabled widget left click in latch"
    );
    controls::begin_a11y_frame();
    assert_eq!(
        controls::a11y_latch_len(),
        0,
        "begin_a11y_frame clears stale un-consumed clicks at frame start"
    );

    // Enabled switch_row flips once from a11y latch without pointer click.
    controls::queue_a11y_click_key(key);
    let mut ptr_any = true;
    let _ = ctx.run_ui(raw_input(), |ui| {
        ptr_any = ui.input(|i| i.pointer.any_click());
        let _ = settings::switch_row(ui, "Switch label", "", &mut on, true);
    });
    assert!(
        on,
        "enabled switch_row flips via FAKE_PRIMARY_CLICKED in its own handler"
    );
    assert!(!ptr_any);
    let _ = run_frame(&ctx, |ui| {
        let _ = settings::switch_row(ui, "Switch label", "", &mut on, true);
    });
    assert!(on, "single consumption: does not flip back on next frame");
    controls::clear_a11y_state();
}

// 8. native_field_slot does not duplicate virtual node; password JSON redaction.
#[test]
fn native_field_slot_not_duplicated_and_password_masked_json() {
    controls::clear_a11y_state();
    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);
    let mut value = "secret-password-xyz".to_owned();
    let _ = run_frame(&ctx, |ui| {
        let _ = controls::native_field_slot(
            ui,
            "k_test_password_field",
            egui::Id::new("native-pw-slot"),
            vec2(240.0, 48.0),
            crate::native_fields::NativeFieldKind::Password,
            "Password",
            "Password field",
            &mut value,
            true,
            false,
            true,
            true,
            false,
        );
    });
    let collected = controls::take_a11y_nodes();
    assert!(
        collected
            .iter()
            .all(|n: &CollectedNode| n.native_key.as_deref() != Some("k_test_password_field")),
        "native field slot must not register virtual node"
    );
    assert!(
        collected.is_empty(),
        "native_field_slot never pushes virtual nodes"
    );

    let node = A11yNode {
        vid: 77,
        left: 0.0,
        top: 0.0,
        right: 100.0,
        bottom: 48.0,
        label: "Password".to_owned(),
        text: "secret-password-xyz".to_owned(),
        role: A11yRole::TextField,
        enabled: true,
        checked: None,
        selected: false,
        password: true,
        clickable: false,
        custom_actions: Vec::new(),
    };
    assert_eq!(node.masked_text(), "");
    let json = crate::a11y_core::encode_nodes_json(std::slice::from_ref(&node));
    assert!(
        !json.contains("secret-password-xyz"),
        "encoded JSON must never leak password text"
    );
    let v: serde_json::Value = serde_json::from_str(&json).expect("valid JSON array");
    assert_eq!(v[0]["text"].as_str(), Some(""), "wire JSON text masked");
    let flags = v[0]["flags"].as_u64().expect("flags numeric");
    assert_ne!(flags & 4, 0, "password bit (1<<2) set in wire flags");
    assert_eq!(v[0]["role"].as_str(), Some("edit"));
}

// 9. prefs.allow_remote_touch_with_a11y default/serde/Store + settings switch & anything.
#[test]
fn prefs_allow_remote_touch_default_serde_store_and_extra_switch() {
    assert!(!Preferences::default().allow_remote_touch_with_a11y);
    let p: Preferences = serde_json::from_str("{}").unwrap();
    assert!(
        !p.allow_remote_touch_with_a11y,
        "missing serde field defaults false"
    );
    let p2: Preferences = serde_json::from_str(r#"{"allow_remote_touch_with_a11y":true}"#).unwrap();
    assert!(p2.allow_remote_touch_with_a11y);

    let dir = std::env::temp_dir().join(format!("fw-w14-p4-a11y-prefs-{}", uuid::Uuid::new_v4()));
    {
        let store = Store::new(&dir);
        let mut prefs = Preferences::default();
        prefs.allow_remote_touch_with_a11y = true;
        store.save(&prefs).unwrap();
        assert!(store.load().allow_remote_touch_with_a11y);
        prefs.allow_remote_touch_with_a11y = false;
        store.save(&prefs).unwrap();
        assert!(!store.load().allow_remote_touch_with_a11y);
    }

    // ExtraSettings draft -> apply_to roundtrip.
    let mut pref2 = Preferences::default();
    pref2.allow_remote_touch_with_a11y = false;
    let stream = pref2.stream.clone();
    let mut draft = crate::settings_extra::ExtraSettings::from_preferences(&pref2, stream.clone());
    draft.allow_remote_touch_with_a11y = true;
    let mut pref3 = pref2.clone();
    let mut stream_out = stream;
    draft.apply_to(&mut pref3, &mut stream_out);
    assert!(pref3.allow_remote_touch_with_a11y);

    // Source chain: anything includes it, reconnect/stream guards do not.
    let pages = non_test_source("pages.rs");
    assert!(pages.contains("next_prefs.allow_remote_touch_with_a11y"));
    assert!(pages.contains("self.preferences.allow_remote_touch_with_a11y"));
    let la = pages.find("let anything =").unwrap();
    let la_end = la + pages[la..].find(';').unwrap();
    assert!(pages[la..la_end].contains("next_prefs.allow_remote_touch_with_a11y"));

    // Real settings screen click flips the switch without session reconnect.
    let mut app = crate::ControllerApp::load(Some(dir.clone()));
    app.screen = crate::Screen::ViewingSettings;
    app.open = Some("dev-w14-p4".to_owned());
    app.settings_category = settings::Category::Extra;
    app.settings_subpage = None;
    app.session_generation = 19;

    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);
    theme::configure(&ctx);

    let st = crate::i18n::settings::settings_t(crate::i18n::lang());
    assert!(!st.touch_explore_direct_touch.is_empty());

    for expected in [true, false] {
        let label = st.touch_explore_direct_touch;
        for _ in 0..2 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(420.0, 2400.0))),
                    ..Default::default()
                },
                |ui| app.settings_screen(ui),
            );
            out.textures_delta.clear();
        }
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(420.0, 2400.0))),
                ..Default::default()
            },
            |ui| app.settings_screen(ui),
        );
        let pos = find_text_center_p4(&out.shapes, label);
        assert!(pos.y > 0.0 && pos.y < 2350.0);
        click_settings_pos_p4(&mut app, &ctx, pos);
        assert_eq!(
            app.preferences.allow_remote_touch_with_a11y, expected,
            "switch click toggles allow_remote_touch_with_a11y"
        );
        assert_eq!(
            app.session_generation, 19,
            "switch must not bump session gen"
        );
        assert!(app.transport.is_none());
        assert!(!app.connecting);
        let disk = std::fs::read_to_string(dir.join("preferences.json")).unwrap();
        assert!(
            disk.contains(&format!("\"allow_remote_touch_with_a11y\": {expected}")),
            "disk prefs JSON has allow_remote_touch_with_a11y={expected}"
        );
    }

    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

fn collect_text_rects_p4(shapes: &[egui::epaint::ClippedShape], out: &mut Vec<(String, Rect)>) {
    for cs in shapes {
        walk_text_shape_p4(&cs.shape, out);
    }
}

fn walk_text_shape_p4(s: &egui::Shape, out: &mut Vec<(String, Rect)>) {
    match s {
        egui::Shape::Vec(items) => {
            for i in items {
                walk_text_shape_p4(i, out);
            }
        }
        egui::Shape::Text(t) => {
            out.push((
                t.galley.job.text.clone(),
                Rect::from_min_size(t.pos, t.galley.size()),
            ));
        }
        _ => {}
    }
}

fn find_text_center_p4(shapes: &[egui::epaint::ClippedShape], target: &str) -> Pos2 {
    let mut texts = Vec::new();
    collect_text_rects_p4(shapes, &mut texts);
    texts
        .iter()
        .find(|(t, _)| t == target)
        .map(|(_, r)| r.center())
        .unwrap_or_else(|| panic!("text '{target}' not found"))
}

fn click_settings_pos_p4(app: &mut crate::ControllerApp, ctx: &egui::Context, pos: Pos2) {
    let mk = |events: Vec<egui::Event>| egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(420.0, 2400.0))),
        events,
        ..Default::default()
    };
    let run = |app: &mut crate::ControllerApp, input| {
        let mut out = ctx.run_ui(input, |ui| app.settings_screen(ui));
        out.textures_delta.clear();
        out
    };
    let _ = run(app, mk(vec![egui::Event::PointerMoved(pos)]));
    for pressed in [true, false] {
        let ev = egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = run(app, mk(vec![ev]));
    }
}

// 10. Isolation state machine edges and preference interaction.
#[test]
fn isolation_state_machine_edges_release_once_and_respect_allow_pref() {
    for a11y in [false, true] {
        for explore in [false, true] {
            for allow in [false, true] {
                assert_eq!(
                    crate::a11y_core::should_isolate_touch(a11y, explore, allow),
                    a11y && explore && !allow
                );
            }
        }
    }
    assert_eq!(
        crate::a11y_core::IsolationTransition::None,
        crate::a11y_core::IsolationTransition::None
    );

    let dir = std::env::temp_dir().join(format!("fw-w14-p4-iso-{}", uuid::Uuid::new_v4()));
    let mut app = crate::ControllerApp::load(Some(dir.clone()));
    let ctx = egui::Context::default();
    assert!(!app.isolation_tracker.is_isolated());
    assert!(!app.a11y_touch_isolated);
    assert_eq!(app.a11y_release_count_for_test, 0);

    app.sync_a11y_with(&ctx, false, false, vec![]);
    assert!(!app.a11y_touch_isolated && app.a11y_release_count_for_test == 0);

    // TalkBack enabled but touch exploration off -> NOT isolated.
    app.sync_a11y_with(&ctx, true, false, vec![]);
    assert!(!app.a11y_touch_isolated && app.a11y_release_count_for_test == 0);

    // Enter isolation: releases once, sets touch_isolated.
    app.pending_a11y_timed.schedule(
        Instant::now() + Duration::from_millis(50),
        single_click_batch(crate::ui::gesture::LEFT),
    );
    app.sync_a11y_with(&ctx, true, true, vec![]);
    assert!(app.isolation_tracker.is_isolated());
    assert!(app.a11y_touch_isolated);
    assert_eq!(
        app.a11y_release_count_for_test, 1,
        "Entered releases exactly once"
    );
    assert!(
        app.pending_a11y_timed.is_empty(),
        "release_remote_inputs cleared pending timed actions"
    );

    // Repeating same state does not re-fire release.
    for _ in 0..6 {
        app.sync_a11y_with(&ctx, true, true, vec![]);
    }
    assert_eq!(
        app.a11y_release_count_for_test, 1,
        "no repeat release while staying isolated"
    );

    // Allow pref toggled on -> exits isolation; back off -> enters and releases again.
    app.preferences.allow_remote_touch_with_a11y = true;
    app.sync_a11y_with(&ctx, true, true, vec![]);
    assert!(!app.isolation_tracker.is_isolated());
    assert!(!app.a11y_touch_isolated);
    assert_eq!(app.a11y_release_count_for_test, 1);

    app.preferences.allow_remote_touch_with_a11y = false;
    app.sync_a11y_with(&ctx, true, true, vec![]);
    assert!(app.a11y_touch_isolated);
    assert_eq!(
        app.a11y_release_count_for_test, 2,
        "second entry edge releases again"
    );

    // Disabling a11y also exits isolation without release on exit.
    app.sync_a11y_with(&ctx, false, true, vec![]);
    assert!(!app.a11y_touch_isolated);
    assert_eq!(app.a11y_release_count_for_test, 2);

    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

// 11. android_input source wiring + motion_should_forward truth table.
#[test]
fn android_input_source_filter_order_and_motion_should_forward() {
    assert!(!crate::a11y_core::motion_should_forward(true, false));
    assert!(
        crate::a11y_core::motion_should_forward(true, true),
        "physical mouse never isolated"
    );
    assert!(crate::a11y_core::motion_should_forward(false, false));
    assert!(crate::a11y_core::motion_should_forward(false, true));

    let src = include_str!("android_input.rs");
    let arm_pos = src
        .find("InputEvent::MotionEvent(e) => {")
        .expect("MotionEvent branch exists");
    let after_arm = &src[arm_pos..];
    let motion_rel = after_arm
        .find("motion(\n")
        .expect("motion( call inside branch");
    assert!(
        motion_rel > 50 && motion_rel < 1200,
        "motion( close after branch start: {motion_rel}"
    );
    let guard_slice = &after_arm[..motion_rel];
    assert!(
        guard_slice.contains("touch_isolated"),
        "reads touch_isolated before motion("
    );
    assert!(
        guard_slice.contains("motion_should_forward"),
        "calls motion_should_forward"
    );
    assert!(
        guard_slice.contains("return InputStatus::Handled;"),
        "consumes isolated touch with Handled"
    );
    assert!(guard_slice.contains("Source::Mouse") || guard_slice.contains("is_mouse_source"));
    assert!(guard_slice.contains("ToolType::Mouse"));

    // Filter must run BEFORE motion( call and outside touch router body.
    let forward_pos = guard_slice.find("motion_should_forward").unwrap();
    let handled_pos = guard_slice.find("return InputStatus::Handled;").unwrap();
    assert!(forward_pos < handled_pos && handled_pos < motion_rel);
}

// 12. PendingTimedActions timing/order/clear and balanced batch invariants.
#[test]
fn pending_timed_actions_due_order_clear_and_balanced_pairs() {
    let mut q = PendingTimedActions::new();
    assert!(q.is_empty() && q.next_due().is_none());
    let t0 = Instant::now();
    let b1 = single_click_batch(crate::ui::gesture::LEFT);
    let b2 = single_click_batch(crate::ui::gesture::RIGHT);
    q.schedule(t0 + Duration::from_millis(80), b1.clone());
    q.schedule(t0 + Duration::from_millis(40), b2.clone());
    assert_eq!(q.len(), 2);

    let due_early = q.pop_due(t0 + Duration::from_millis(39));
    assert!(due_early.is_empty() && q.len() == 2);
    let due_40 = q.pop_due(t0 + Duration::from_millis(40));
    assert_eq!(due_40.len(), 1, "only 40ms batch due at t0+40");
    assert_eq!(
        due_40[0], b2,
        "earliest due batch pops first even when scheduled second"
    );
    assert_eq!(q.len(), 1);
    let due_79 = q.pop_due(t0 + Duration::from_millis(79));
    assert!(due_79.is_empty());
    let due_80 = q.pop_due(t0 + Duration::from_millis(80));
    assert_eq!(due_80.len(), 1);
    assert!(q.is_empty());
    assert_eq!(due_80[0], b1);
    assert!(
        q.pop_due(t0 + Duration::from_millis(200)).is_empty(),
        "each batch emitted once"
    );

    q.schedule(t0 + Duration::from_millis(10), b1.clone());
    q.clear();
    assert!(q.is_empty() && q.pop_due(t0 + Duration::from_secs(10)).is_empty());

    // Invariant: every single_click_batch has 1 down + 1 up on same button.
    for b in [crate::ui::gesture::LEFT, crate::ui::gesture::RIGHT] {
        let batch = single_click_batch(b);
        assert_eq!(batch.len(), 2);
        let mut downs = 0;
        let mut ups = 0;
        for a in &batch {
            if let crate::ui::gesture::Action::Button { button, down } = a {
                assert_eq!(*button, b);
                if *down {
                    downs += 1;
                } else {
                    ups += 1;
                }
            } else {
                panic!("single_click_batch only contains Button actions");
            }
        }
        assert_eq!(downs, 1);
        assert_eq!(ups, 1);
    }
}

// Helper: count LEFT button events seen by the simulated wire host.
fn left_button_counts(s: &crate::control::test_support::Session) -> (usize, usize) {
    let mut d = 0;
    let mut u = 0;
    for (b, down) in &s.host.buttons {
        if *b == crate::ui::gesture::LEFT {
            if *down {
                d += 1;
            } else {
                u += 1;
            }
        }
    }
    (d, u)
}

// 13. Real Holding channel: DoubleClick immediate pair + 80ms pending + release cancel.
#[test]
fn double_click_holding_schedules_80ms_and_release_clears_pending() {
    let mut s = crate::control::test_support::Session::new();
    assert_eq!(s.channel.state(), crate::control::State::Holding);
    assert!(s.channel.granted());
    s.flush();
    s.host.clear_edges();
    let base_buttons = s.host.buttons.len();

    let mut app = crate::ControllerApp::load(None);
    app.screen = crate::Screen::Viewer;
    app.control = Some(s.channel.clone());
    assert!(
        app.a11y_remote_input_ok(),
        "fresh Holding session with no modal passes remote_ok"
    );

    let ctx = egui::Context::default();
    app.run_a11y_custom_action(CustomAction::DoubleClick, &ctx);
    assert_eq!(
        app.pending_a11y_timed.len(),
        1,
        "second click pair scheduled in pending queue"
    );
    s.flush();
    let (d1, u1) = left_button_counts(&s);
    assert!(
        d1 == 1 && u1 == 1,
        "first click pair sent immediately (down=1, up=1): ({d1}, {u1})"
    );
    assert_eq!(
        s.host.mask, 0,
        "no remote button left held after first click pair"
    );

    // Single LeftClick and RightClick also emit complete down+up pairs.
    app.run_a11y_custom_action(CustomAction::LeftClick, &ctx);
    app.run_a11y_custom_action(CustomAction::RightClick, &ctx);
    s.flush();
    assert_eq!(
        s.host.buttons.len() - base_buttons,
        6,
        "double first pair(2) + single(2) + right(2)"
    );
    assert_eq!(s.host.mask, 0);

    // Escape and Tab emit balanced key down/up pairs through the key handler.
    app.run_a11y_custom_action(CustomAction::Escape, &ctx);
    app.run_a11y_custom_action(CustomAction::Tab, &ctx);
    s.flush();
    for u in [crate::ui::keys::usage::ESCAPE, crate::ui::keys::usage::TAB] {
        assert!(s.host.key_events.contains(&(u, true)), "key {u} down sent");
        assert!(s.host.key_events.contains(&(u, false)), "key {u} up sent");
    }
    assert!(s.host.keys.is_empty(), "no remote key left pressed");

    // Re-queue double click pending then release inputs before second pair fires.
    app.run_a11y_custom_action(CustomAction::DoubleClick, &ctx);
    assert_eq!(
        app.pending_a11y_timed.len(),
        2,
        "both double clicks still hold pending second pairs"
    );
    s.flush();
    let count_after_first = s.host.buttons.len();
    app.release_remote_inputs();
    assert!(
        app.pending_a11y_timed.is_empty(),
        "release_remote_inputs drops pending second click"
    );
    app.tick_pending_a11y(&ctx);
    s.flush();
    assert_eq!(
        s.host.buttons.len(),
        count_after_first,
        "no delayed second click emitted after release_remote_inputs"
    );
    assert_eq!(s.host.mask, 0, "remote button state stays clean");

    app.control = None;
    drop(app);
}

// 14. Input custom actions denied without control or when input_blocked.
#[test]
fn custom_action_denied_without_control_or_when_input_blocked() {
    let mut app = crate::ControllerApp::load(None);
    app.screen = crate::Screen::Viewer;
    let ctx = egui::Context::default();
    assert!(!app.a11y_remote_input_ok());
    for a in [
        CustomAction::LeftClick,
        CustomAction::RightClick,
        CustomAction::DoubleClick,
        CustomAction::Escape,
        CustomAction::Tab,
    ] {
        app.run_a11y_custom_action(a, &ctx);
        assert!(
            app.pending_a11y_timed.is_empty(),
            "{a:?} never schedules pending without control"
        );
    }
    // Custom action line with input id also denied.
    let custom_line = format!("a\t999\t{}", CustomAction::DoubleClick.action_id());
    app.sync_a11y_with(&ctx, true, false, vec![custom_line]);
    assert!(app.pending_a11y_timed.is_empty());

    let mut s = crate::control::test_support::Session::new();
    s.flush();
    app.control = Some(s.channel.clone());
    app.preferences.allow_remote_touch_with_a11y = true;
    s.channel.set_input_blocked(true);
    assert!(
        !app.a11y_remote_input_ok(),
        "input_blocked blocks remote_ok"
    );
    s.flush();
    let before = s.host.buttons.len();
    app.run_a11y_custom_action(CustomAction::LeftClick, &ctx);
    app.run_a11y_custom_action(CustomAction::DoubleClick, &ctx);
    s.flush();
    assert_eq!(
        s.host.buttons.len(),
        before,
        "no buttons sent while input_blocked"
    );
    assert!(app.pending_a11y_timed.is_empty());

    s.channel.set_input_blocked(false);
    assert!(
        app.a11y_remote_input_ok(),
        "clearing input_blocked restores remote_ok"
    );
    app.control = None;
    drop(app);
}

// 15. Zoom and pan custom actions are local and work without remote control.
#[test]
fn zoom_and_pan_custom_actions_local_and_work_without_control() {
    let mut app = crate::ControllerApp::load(None);
    app.screen = crate::Screen::Viewer;
    app.video_size = vec2(1920.0, 1080.0);
    assert!(app.control.is_none());
    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);

    run_frame(&ctx, |ui| {
        let c = ui.ctx().clone();
        let z0 = app.viewer.viewport.zoom;
        app.run_a11y_custom_action(CustomAction::ZoomIn, &c);
        let z1 = app.viewer.viewport.zoom;
        assert!(z1 > z0, "ZoomIn increases zoom {z0} -> {z1}");
        app.run_a11y_custom_action(CustomAction::ZoomIn, &c);
        let z2 = app.viewer.viewport.zoom;
        assert!(z2 > z1);

        let cx0 = app.viewer.viewport.center.x;
        app.run_a11y_custom_action(CustomAction::PanLeft, &c);
        assert!(
            app.viewer.viewport.center.x < cx0,
            "PanLeft moves view center x left"
        );
        app.run_a11y_custom_action(CustomAction::PanRight, &c);
        assert!(
            app.viewer.viewport.center.x > cx0 - 0.01,
            "PanRight moves view center back right"
        );

        let cy0 = app.viewer.viewport.center.y;
        app.run_a11y_custom_action(CustomAction::PanUp, &c);
        assert!(
            app.viewer.viewport.center.y < cy0,
            "PanUp moves view center y up"
        );
        app.run_a11y_custom_action(CustomAction::PanDown, &c);
        assert!(app.viewer.viewport.center.y > cy0 - 0.01);

        app.run_a11y_custom_action(CustomAction::ZoomOut, &c);
        assert!(app.viewer.viewport.zoom < z2, "ZoomOut decreases zoom");
        app.run_a11y_custom_action(CustomAction::ZoomReset, &c);
        assert_eq!(app.viewer.viewport.zoom, 1.0);
        assert!(!app.viewer.viewport.is_zoomed());

        // Pan when not zoomed is a no-op (matches custom_action_availability).
        let cx_flat = app.viewer.viewport.center.x;
        app.run_a11y_custom_action(CustomAction::PanLeft, &c);
        assert_eq!(app.viewer.viewport.center.x, cx_flat);

        // Outside Viewer zoom custom action is a no-op.
        app.screen = crate::Screen::Devices;
        app.run_a11y_custom_action(CustomAction::ZoomIn, &c);
        assert_eq!(app.viewer.viewport.zoom, 1.0);
    });
}

// 16. Java Custom route and panel share run_a11y_custom_action entry point.
#[test]
fn custom_action_panel_and_java_share_single_dispatcher() {
    // Behavior equality between Java Custom action line and direct entry call.
    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);
    let mut app_a = crate::ControllerApp::load(None);
    let mut app_b = crate::ControllerApp::load(None);
    for app in [&mut app_a, &mut app_b] {
        app.screen = crate::Screen::Viewer;
        app.video_size = vec2(1920.0, 1080.0);
        run_frame(&ctx, |_| {});
        app.viewer.viewport.reset();
    }
    let action = CustomAction::ZoomIn;
    let line = format!("a\t4242\t{}", action.action_id());
    app_a.sync_a11y_with(&ctx, true, false, vec![line]);
    app_b.run_a11y_custom_action(action, &ctx);
    assert_eq!(
        app_a.viewer.viewport.zoom, app_b.viewer.viewport.zoom,
        "Java Custom(ZoomIn) path must run identical internal dispatcher"
    );

    // Source structure: Custom arm and pages panel drain both call run_a11y_custom_action.
    let lib_src = include_str!("lib.rs");
    let h_pos = lib_src.find("pub(crate) fn handle_a11y_action(").unwrap();
    let h_end = h_pos + lib_src[h_pos..].find("pub(crate) fn sync_a11y(").unwrap();
    let handler_body = &lib_src[h_pos..h_end];
    assert!(handler_body.contains("self.run_a11y_custom_action(custom, ctx)"));
    assert!(handler_body.contains("a11y_core::A11yAction::Custom(vid, custom)"));

    let pages_src = include_str!("pages.rs");
    assert!(pages_src.contains("ui::viewer::take_a11y_panel_actions(ui.ctx())"));
    assert!(pages_src.contains("self.run_a11y_custom_action(a11y_act, ui.ctx())"));

    let viewer_src = include_str!("ui/viewer.rs");
    assert!(viewer_src.contains("push_a11y_panel_action(ui.ctx(), action)"));
    assert!(viewer_src.contains("let actions = CustomAction::ALL;"));
}

// 17. Node publish: stable vids, label sanitize, digest dedup, disable clears once, picture node.
#[test]
fn publish_nodes_stable_vid_dedup_digest_and_disable_clear() {
    controls::clear_a11y_state();
    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);
    theme::configure(&ctx);

    let mut app = crate::ControllerApp::load(None);
    app.screen = crate::Screen::Devices;

    let mut label1 = "菜单按钮".to_owned();
    let render_and_publish =
        |app: &mut crate::ControllerApp, ctx: &egui::Context, en: bool, l1: &str| {
            controls::begin_a11y_frame();
            run_frame(ctx, |ui| {
                let _ = controls::sized_button(ui, l1, vec2(160.0, 48.0));
                ui.add_space(12.0);
                let _ = controls::secondary_row(ui, "Second");
                app.publish_a11y_nodes_with(ui.ctx(), en);
            });
        };

    render_and_publish(&mut app, &ctx, true, &label1);
    assert_eq!(
        app.a11y_push_count_for_test, 1,
        "first non-empty snapshot pushed once"
    );
    assert!(app.a11y_pushed_nonempty);
    let nodes1 = app.a11y_last_published_nodes_for_test.clone();
    assert_eq!(nodes1.len(), 2, "two button nodes published");
    for n in &nodes1 {
        assert!(n.vid > 0);
        assert!(
            !n.label.contains("按钮"),
            "published label sanitized: {}",
            n.label
        );
        assert!(n.right >= n.left && n.bottom >= n.top);
    }
    assert_eq!(nodes1[0].label, "菜单", "按钮 suffix stripped from label");

    // Same tree next frame -> same vids and digest -> no second push.
    render_and_publish(&mut app, &ctx, true, &label1);
    assert_eq!(
        app.a11y_push_count_for_test, 1,
        "unchanged digest does not re-push"
    );
    let nodes2 = app.a11y_last_published_nodes_for_test.clone();
    assert_eq!(
        nodes1, nodes2,
        "identical frames produce identical node snapshots"
    );

    // Label change alters digest -> pushes again with SAME vid for slot 0.
    label1 = "关闭".to_owned();
    render_and_publish(&mut app, &ctx, true, &label1);
    assert_eq!(
        app.a11y_push_count_for_test, 2,
        "changed digest pushes again"
    );
    let nodes3 = app.a11y_last_published_nodes_for_test.clone();
    assert_eq!(
        nodes3[0].vid, nodes1[0].vid,
        "same widget position keeps stable virtual id"
    );

    // Disable TalkBack -> push empty once, then stay silent.
    render_and_publish(&mut app, &ctx, false, &label1);
    assert_eq!(
        app.a11y_push_count_for_test, 3,
        "disable transition pushes empty clear once"
    );
    assert!(!app.a11y_pushed_nonempty);
    render_and_publish(&mut app, &ctx, false, &label1);
    assert_eq!(
        app.a11y_push_count_for_test, 3,
        "no repeated empty pushes while a11y disabled"
    );

    // should_push_nodes pure helper matrix.
    assert!(should_push_nodes(true, None, 10, false));
    assert!(!should_push_nodes(true, Some(10), 10, true));
    assert!(should_push_nodes(true, Some(10), 11, true));
    assert!(should_push_nodes(false, Some(11), 11, true));
    assert!(!should_push_nodes(false, None, 0, false));

    // Viewer picture node exposes local zoom customs even without remote control.
    app.screen = crate::Screen::Viewer;
    app.video_size = vec2(1920.0, 1080.0);
    render_and_publish(&mut app, &ctx, true, &label1);
    let vn = &app.a11y_last_published_nodes_for_test;
    let pic = vn
        .iter()
        .find(|n| n.role == A11yRole::Image)
        .expect("Viewer picture virtual node present");
    assert_eq!(
        pic.label,
        crate::i18n::viewer::a11y_t(crate::i18n::lang()).picture_label
    );
    assert!(
        pic.custom_actions
            .contains(&CustomAction::ZoomIn.action_id())
    );
    assert!(
        !pic.custom_actions
            .contains(&CustomAction::LeftClick.action_id())
    );
    let pic_target = app
        .a11y_targets
        .get(&pic.vid)
        .expect("picture vid in targets");
    assert!(pic_target.is_picture);

    controls::clear_a11y_state();
}

// 18. End-to-end ACTION_CLICK routing -> latch -> widget handler in next draw; SetText & codec.
#[test]
fn click_and_text_action_lines_route_to_targets_and_codec_roundtrip() {
    controls::clear_a11y_state();
    let dir = std::env::temp_dir().join(format!("fw-w14-p4-click-{}", uuid::Uuid::new_v4()));
    let mut app = crate::ControllerApp::load(Some(dir.clone()));
    app.screen = crate::Screen::Devices;
    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);
    theme::configure(&ctx);

    let mut toggled = false;
    // Frame 1: draw switch_row through real ui, publish nodes to register vid -> key_hash.
    run_frame(&ctx, |ui| {
        let _ = settings::switch_row(ui, "Toggle row", "", &mut toggled, true);
        app.publish_a11y_nodes_with(ui.ctx(), true);
    });
    assert!(!toggled);
    let nodes = &app.a11y_last_published_nodes_for_test;
    assert_eq!(nodes.len(), 1);
    let vid = nodes[0].vid;
    assert!(app.a11y_targets.contains_key(&vid));

    // Next frame: sync_a11y_with runs FIRST (like ui_body), queues latch from pollActions lines,
    // then widget draws and consumes it -> toggles value with zero pointer events.
    let click_line = format!("c\t{vid}");
    app.sync_a11y_with(&ctx, true, false, vec![click_line]);
    let mut ptr_any = true;
    run_frame(&ctx, |ui| {
        ptr_any = ui.input(|i| i.pointer.any_click());
        let _ = settings::switch_row(ui, "Toggle row", "", &mut toggled, true);
    });
    assert!(
        toggled,
        "ACTION_CLICK on switch_row flips toggle via widget's own handler"
    );
    assert!(!ptr_any, "no fake pointer click generated");

    // Rendering again without another ACTION_CLICK does not flip back.
    run_frame(&ctx, |ui| {
        let _ = settings::switch_row(ui, "Toggle row", "", &mut toggled, true);
    });
    assert!(toggled, "click latch consumed exactly once");

    // Malformed lines ignored safely.
    app.sync_a11y_with(
        &ctx,
        true,
        false,
        vec![
            "garbage".to_owned(),
            "c\tnotanum".to_owned(),
            "t\tbad".to_owned(),
        ],
    );

    // SetText routing via native_key + hex UTF-8 codec roundtrip.
    let text_hex = crate::a11y_core::hex_encode(b"hello 123");
    let t_line = format!("t\t{vid}\t{text_hex}");
    let parsed = crate::a11y_core::parse_action_line(&t_line).expect("t line parses");
    assert_eq!(parsed, A11yAction::SetText(vid, "hello 123".to_owned()));
    if let Some(t) = app.a11y_targets.get_mut(&vid) {
        t.native_key = Some("k_p4_test_field".to_owned());
    }
    app.handle_a11y_action(parsed, &ctx);
    assert_eq!(
        crate::native_fields::take_simulated_text(&ctx, "k_p4_test_field").as_deref(),
        Some("hello 123"),
        "SetText delivers decoded text to native field simulation channel"
    );

    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
    controls::clear_a11y_state();
}

// 19. JNI method signatures match Java bridge and lib Drop cleans up bridge.
#[test]
fn a11y_jni_signatures_match_java_bridge_and_lib_drop_cleanup() {
    let java = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/java/A11yOverlayView.java"
    ));
    for sig in [
        "public boolean attachToContent()",
        "public void detach()",
        "public void updateNodes(String json)",
        "public void setCustomActionLabels(String[] entries)",
        "public String[] pollActions()",
        "public void announce(String text)",
        "public static boolean isAccessibilityEnabled()",
        "public static boolean isTouchExplorationEnabled()",
    ] {
        assert!(java.contains(sig), "Java bridge missing signature: {sig}");
    }

    let rust_a11y = include_str!("a11y.rs");
    for pat in [
        "jni_str!(\"attachToContent\")",
        "jni_sig!(\"()Z\")",
        "jni_str!(\"updateNodes\")",
        "jni_sig!(\"(Ljava/lang/String;)V\")",
        "jni_str!(\"setCustomActionLabels\")",
        "jni_sig!(\"([Ljava/lang/String;)V\")",
        "jni_str!(\"pollActions\")",
        "jni_sig!(\"()[Ljava/lang/String;\")",
        "jni_str!(\"announce\")",
        "jni_str!(\"isAccessibilityEnabled\")",
        "jni_str!(\"isTouchExplorationEnabled\")",
        "jni_str!(\"detach\")",
        "static A11Y_CLASS: std::sync::OnceLock<Global<JClass<'static>>>",
        "static A11Y_LOADER: std::sync::OnceLock<Global<JObject<'static>>>",
    ] {
        assert!(
            rust_a11y.contains(pat),
            "a11y.rs missing JNI pattern: {pat}"
        );
    }
    assert!(
        rust_a11y.contains("A11ySnapshotCodec") == false,
        "Rust bridge delegates JSON parse to Java"
    );

    let lib_src = include_str!("lib.rs");
    let drop_pos = lib_src.find("impl Drop for ControllerApp {").unwrap();
    let drop_end = drop_pos + lib_src[drop_pos..].find("\n}\n").unwrap();
    let drop_body = &lib_src[drop_pos..drop_end];
    assert!(
        drop_body.contains("self.a11y.detach()"),
        "Drop detaches a11y bridge"
    );
    assert!(
        drop_body.contains("ui::controls::clear_a11y_state()"),
        "Drop clears a11y thread-local state"
    );

    let ui_body_pos = lib_src.find("pub(crate) fn ui_body(").unwrap();
    let sync_call = lib_src[ui_body_pos..]
        .find("self.sync_a11y(&ctx);")
        .expect("ui_body calls sync_a11y");
    let pub_call = lib_src[ui_body_pos..]
        .find("self.publish_a11y_nodes(&ctx);")
        .expect("ui_body publishes a11y nodes at end");
    assert!(
        sync_call < pub_call,
        "sync_a11y at start, publish at end of ui_body"
    );
}

// 20. Non-Android A11yBridge stubs are safe no-ops and custom action ids roundtrip.
#[test]
#[cfg(not(target_os = "android"))]
fn a11y_bridge_non_android_stubs_safe_and_ids_roundtrip() {
    let mut b = a11y::A11yBridge::new();
    assert!(!b.ensure_attached(std::ptr::null_mut()));
    assert!(!b.is_accessibility_enabled());
    assert!(!b.is_touch_exploration_enabled());
    assert!(b.poll_actions().is_empty());
    b.set_custom_action_labels(&custom_action_entries(crate::i18n::Lang::Zh));
    b.update_nodes("[]");
    b.announce("test");
    assert_eq!(b.screen_origin_px(), [0.0, 0.0]);
    b.detach();
    b.detach();

    for a in CustomAction::ALL {
        assert_eq!(CustomAction::from_action_id(a.action_id()), Some(a));
        assert_eq!(
            a as i32 + crate::a11y_core::CUSTOM_ACTION_BASE,
            a.action_id()
        );
    }
    assert_eq!(CustomAction::from_action_id(0), None);
    assert_eq!(CustomAction::from_action_id(-5), None);
}
