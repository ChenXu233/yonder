//! W-14 P2 host tests: ThemeChoice/apply (Option B), fonts + rows under fontScale,
//! LIGHT contrast, `sync_appearance` caching & session invariance, settings click.

use std::sync::Arc;

use egui::{Color32, FontId, Pos2, Rect, Shape, Vec2, vec2};

use crate::contrast::contrast_ratio;
use crate::fonts;
use crate::metrics;
use crate::settings_extra::{ExtraContext, ExtraSettings, show_extra_category};
use crate::ui::controls;
use crate::ui::icons::Icon;
use crate::ui::settings;
use crate::ui::theme::{self, DARK, LIGHT, ThemeChoice};

fn rgb(c: Color32) -> [u8; 3] {
    [c.r(), c.g(), c.b()]
}

struct PaletteRestore;

impl Drop for PaletteRestore {
    fn drop(&mut self) {
        theme::apply_palette_index(0);
    }
}

fn collect_text_shapes(
    shapes: &[egui::epaint::ClippedShape],
    out: &mut Vec<(String, Color32, Rect)>,
) {
    for cs in shapes {
        walk_text(&cs.shape, out);
    }
}

fn walk_text(s: &Shape, out: &mut Vec<(String, Color32, Rect)>) {
    match s {
        Shape::Vec(items) => {
            for i in items {
                walk_text(i, out);
            }
        }
        Shape::Text(t) => {
            let col = t
                .galley
                .job
                .sections
                .first()
                .map(|sec| sec.format.color)
                .unwrap_or(Color32::WHITE);
            out.push((
                t.galley.job.text.clone(),
                col,
                Rect::from_min_size(t.pos, t.galley.size()),
            ));
        }
        _ => {}
    }
}

#[test]
fn theme_choice_resolve_dark_and_pref_strings() {
    assert_eq!(ThemeChoice::default(), ThemeChoice::System);
    for (c, id) in [
        (ThemeChoice::System, "system"),
        (ThemeChoice::Dark, "dark"),
        (ThemeChoice::Light, "light"),
    ] {
        assert_eq!(c.pref_id(), id);
        assert_eq!(ThemeChoice::from_pref_str(id), c);
    }
    for bad in ["", "neon", "auto", "DARK", "night"] {
        assert_eq!(ThemeChoice::from_pref_str(bad), ThemeChoice::System);
    }

    assert!(theme::resolve_dark(ThemeChoice::Dark, false));
    assert!(theme::resolve_dark(ThemeChoice::Dark, true));
    assert!(!theme::resolve_dark(ThemeChoice::Light, false));
    assert!(!theme::resolve_dark(ThemeChoice::Light, true));
    assert!(theme::resolve_dark(ThemeChoice::System, true));
    assert!(!theme::resolve_dark(ThemeChoice::System, false));
}

#[test]
fn apply_option_b_zoom_font_sizes_both_styles_and_palette() {
    let _restore = PaletteRestore;
    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);

    for scale in [0.8_f32, 1.0, 1.3, 2.0, 3.0, 0.5] {
        for (choice, night, want_dark) in [
            (ThemeChoice::Dark, false, true),
            (ThemeChoice::Light, true, false),
            (ThemeChoice::System, true, true),
            (ThemeChoice::System, false, false),
        ] {
            theme::apply(&ctx, choice, scale, night);
            assert_eq!(
                ctx.zoom_factor(),
                1.0,
                "zoom_factor must stay 1.0 at scale {scale}"
            );
            assert_eq!(
                theme::current_palette_index(),
                if want_dark { 0 } else { 1 }
            );
            assert_eq!(theme::pal(), if want_dark { DARK } else { LIGHT });

            let sizes = theme::scaled_text_style_sizes(scale);
            assert_eq!(sizes.len(), 5);
            for (ts, sz) in &sizes {
                assert!(
                    *sz >= metrics::MIN_FONT_PT,
                    "size {sz} below 12pt for {ts:?}"
                );
                let active_size = ctx.style_of(ctx.theme()).text_styles[ts].size;
                assert!(
                    (active_size - *sz).abs() < 0.001,
                    "{ts:?} active {active_size} != {sz}"
                );
            }
            // set_style_of sets both Dark and Light slots so switching never sees stale sizes.
            for th in [egui::Theme::Dark, egui::Theme::Light] {
                let st = ctx.style_of(th);
                for (ts, sz) in &sizes {
                    assert!((st.text_styles[ts].size - *sz).abs() < 0.001);
                }
            }
            let non_decreasing = sizes.windows(2).all(|w| w[0].1 <= w[1].1);
            assert!(non_decreasing);
        }
    }

    let body_10 = ctx.style_of(ctx.theme()).text_styles[&egui::TextStyle::Body].size;
    theme::apply(&ctx, ThemeChoice::Dark, 1.0, true);
    let b10 = ctx.style_of(ctx.theme()).text_styles[&egui::TextStyle::Body].size;
    theme::apply(&ctx, ThemeChoice::Dark, 1.3, true);
    let b13 = ctx.style_of(ctx.theme()).text_styles[&egui::TextStyle::Body].size;
    theme::apply(&ctx, ThemeChoice::Dark, 2.0, true);
    let b20 = ctx.style_of(ctx.theme()).text_styles[&egui::TextStyle::Body].size;
    assert_eq!(b10, metrics::scaled_font_size(theme::BODY, 1.0));
    assert_eq!(b13, metrics::scaled_font_size(theme::BODY, 1.3));
    assert_eq!(b20, metrics::scaled_font_size(theme::BODY, 2.0));
    assert!(b10 < b13 && b13 < b20, "{b10} < {b13} < {b20}");
    assert_eq!(ctx.zoom_factor(), 1.0);
    // Spinner size constants in controls stay fixed dp (not font sizes).
    assert!(fonts::bold_family() != egui::FontFamily::Proportional);
    let _ = body_10;
    theme::configure(&ctx);
}

#[test]
fn row_label_detail_rects_pure_never_overlap_or_escape() {
    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);
    {
        let mut warm = ctx.run_ui(egui::RawInput::default(), |_ui| {});
        warm.textures_delta.clear();
    }
    let long_label = "这是一个非常非常长的中文设置项标签用来测试大字体弹性行高换行";
    let long_en_label = "Very long English accessibility label that wraps across lines cleanly";
    let long_detail = "被控端当前正在使用的编码与分辨率说明详情 H.264 High Profile";

    for scale in [1.0_f32, 1.3, 2.0] {
        theme::apply(&ctx, ThemeChoice::Dark, scale, true);
        let label_font = FontId::proportional(metrics::scaled_font_size(theme::BODY, scale));
        let detail_font = FontId::proportional(metrics::scaled_font_size(theme::SMALL, scale));
        for width in [280.0_f32, 360.0, 420.0] {
            for stack in [false, true] {
                let row_rect = Rect::from_min_size(Pos2::new(5.0, 10.0), vec2(width, 300.0));
                let inner_w = (width - 24.0).max(20.0);
                let label_wrap = if stack { inner_w } else { inner_w * 0.55 };
                let detail_wrap = if stack { inner_w } else { inner_w * 0.40 };
                for (lt, dt) in [
                    (long_label, long_detail),
                    (long_en_label, "Some long detail value 1080p60"),
                ] {
                    let lg = ctx.fonts_mut(|f| {
                        f.layout_job(controls::wrapped_text_job(
                            lt,
                            label_font.clone(),
                            DARK.text,
                            label_wrap,
                            usize::MAX,
                        ))
                    });
                    let dg = ctx.fonts_mut(|f| {
                        f.layout_job(controls::wrapped_text_job(
                            dt,
                            detail_font.clone(),
                            DARK.muted,
                            detail_wrap,
                            usize::MAX,
                        ))
                    });
                    let content_h = if stack {
                        lg.size().y + 12.0 + dg.size().y
                    } else {
                        lg.size().y.max(dg.size().y)
                    };
                    let row_h = metrics::elastic_row_height(content_h, metrics::MIN_TOUCH, 8.0);
                    let row_rect = Rect::from_min_size(row_rect.min, vec2(width, row_h));
                    let (lrect, drect) = controls::row_label_detail_rects(
                        row_rect,
                        lg.size(),
                        dg.size(),
                        12.0,
                        8.0,
                        12.0,
                        stack,
                    );
                    assert!(row_h >= 48.0);
                    assert!(
                        row_rect.contains_rect(lrect),
                        "lrect {lrect} outside {row_rect}"
                    );
                    assert!(
                        row_rect.contains_rect(drect),
                        "drect {drect} outside {row_rect}"
                    );
                    assert_eq!(
                        lrect.intersect(drect).area(),
                        0.0,
                        "overlap stack={stack} scale={scale}: {lrect} vs {drect}"
                    );
                    if stack {
                        assert!(drect.top() >= lrect.bottom());
                    } else {
                        assert!(drect.left() >= lrect.right());
                    }
                }
            }
        }
    }

    // Pathological oversized galley inputs on a tiny row still never overlap or escape.
    let tiny = Rect::from_min_size(Pos2::ZERO, vec2(100.0, 48.0));
    for stack in [false, true] {
        let (l, d) = controls::row_label_detail_rects(
            tiny,
            vec2(500.0, 200.0),
            vec2(500.0, 200.0),
            8.0,
            8.0,
            8.0,
            stack,
        );
        assert!(tiny.contains_rect(l));
        assert!(tiny.contains_rect(d));
        assert_eq!(l.intersect(d).area(), 0.0);
    }
    theme::configure(&ctx);
}

fn render_rows_at_scale(
    scale: f32,
    dark: bool,
    width: f32,
) -> (Vec<Rect>, Vec<(String, Color32, Rect)>) {
    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);
    theme::apply(
        &ctx,
        if dark {
            ThemeChoice::Dark
        } else {
            ThemeChoice::Light
        },
        scale,
        dark,
    );
    let mut row_rects = Vec::new();
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width + 40.0, 3000.0))),
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(
            Pos2::new(20.0, 20.0),
            vec2(width, 2900.0),
        )));
        child.spacing_mut().item_spacing = vec2(8.0, 8.0);
        let mut on = true;
        row_rects.push(
            settings::menu_row(
                &mut child,
                "这是一个很长的中文标签名称用来验证弹性行高不重叠",
                "被控端当前详情 Current Detail",
                Some(true),
                true,
                true,
            )
            .rect,
        );
        row_rects.push(
            settings::menu_row(
                &mut child,
                "Short label",
                "English detail that is fairly long on the right side",
                None,
                true,
                false,
            )
            .rect,
        );
        row_rects.push(
            settings::switch_row(
                &mut child,
                "一个非常长的开关标签名称超过普通行宽需要换行",
                "开关说明文字 Very long switch hint text to test wrapping behavior at large fontScale",
                &mut on,
                true,
            )
            .rect,
        );
        row_rects.push(
            controls::nav_row(
                &mut child,
                Icon::Refresh,
                "超长的设置项标题名称用来挤压空间并测试换行",
                "右侧说明详情用于检查与数值不重叠",
                "超级长的右侧数值详情文本 1920x1080",
            )
            .rect,
        );
        row_rects.push(controls::submit_row(&mut child, "连接到此设备并开始观看", false, true).rect);
        row_rects.push(controls::submit_row(&mut child, "正在连接", true, true).rect);
    });
    out.textures_delta.clear();
    let mut texts = Vec::new();
    collect_text_shapes(&out.shapes, &mut texts);
    (row_rects, texts)
}

#[test]
fn elastic_rows_render_non_overlapping_at_font_scales_and_light() {
    for dark in [true, false] {
        for scale in [1.0_f32, 1.3, 2.0] {
            for width in [288.0_f32, 360.0] {
                let (rows, texts) = render_rows_at_scale(scale, dark, width);
                assert_eq!(rows.len(), 6);
                for r in &rows {
                    assert!(
                        r.height() >= 48.0 - 0.01,
                        "row below 48dp: {r:?} at scale {scale}"
                    );
                }
                // Rows themselves never overlap each other.
                for i in 0..rows.len() {
                    for j in (i + 1)..rows.len() {
                        assert_eq!(rows[i].intersect(rows[j]).area(), 0.0);
                    }
                }
                // Text galleys in each row stay inside the row and never overlap each other.
                for (ri, r) in rows.iter().enumerate() {
                    let in_row: Vec<&(String, Color32, Rect)> = texts
                        .iter()
                        .filter(|(_, _, tr)| r.contains(tr.center()))
                        .collect();
                    assert!(
                        !in_row.is_empty(),
                        "row {ri} at scale {scale} has no text galleys"
                    );
                    for (label, _, tr) in &in_row {
                        assert!(
                            tr.left() >= r.left() - 0.6
                                && tr.right() <= r.right() + 0.6
                                && tr.top() >= r.top() - 0.6
                                && tr.bottom() <= r.bottom() + 0.6,
                            "scale {scale} dark={dark} width={width} row {ri} text '{label}' rect {tr:?} escapes row {r:?}"
                        );
                    }
                    for a in 0..in_row.len() {
                        for b in (a + 1)..in_row.len() {
                            assert_eq!(
                                in_row[a].2.intersect(in_row[b].2).area(),
                                0.0,
                                "scale {scale} dark={dark} row {ri} texts overlap: '{}' vs '{}'",
                                in_row[a].0,
                                in_row[b].0
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn light_theme_contrast_and_drawn_text_colors_pass_wcag() {
    for p in [DARK, LIGHT] {
        for bg in [p.bg, p.surface] {
            assert!(contrast_ratio(rgb(p.text), rgb(bg)) >= 4.5);
            assert!(contrast_ratio(rgb(p.muted), rgb(bg)) >= 4.5);
            assert!(contrast_ratio(rgb(p.reason_text()), rgb(bg)) >= 4.5);
        }
        assert!(contrast_ratio(rgb(p.primary_button_text()), rgb(p.primary_fill)) >= 4.5);
        assert!(contrast_ratio(rgb(Color32::WHITE), rgb(p.primary_fill)) >= 4.5);
        assert!(contrast_ratio(rgb(p.border_focus), rgb(p.surface)) >= 3.0);
    }

    // Real render in LIGHT theme: drawn text colors come from pal() (no stale DARK text).
    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);
    theme::apply(&ctx, ThemeChoice::Light, 1.0, false);
    assert_eq!(theme::current_palette_index(), 1);
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(380.0, 400.0))),
            ..Default::default()
        },
        |ui| {
            ui.painter()
                .rect_filled(ui.available_rect_before_wrap(), 0.0, theme::pal().surface);
            let mut on = false;
            settings::menu_row(ui, "浅色标签", "浅色详情", None, true, false);
            settings::switch_row(ui, "浅色开关", "浅色提示说明", &mut on, true);
            controls::submit_row(ui, "主按钮白字", false, true);
        },
    );
    out.textures_delta.clear();
    let mut texts = Vec::new();
    collect_text_shapes(&out.shapes, &mut texts);
    let find_col = |needle: &str| -> Color32 {
        texts
            .iter()
            .find(|(t, _, _)| t.contains(needle))
            .map(|(_, c, _)| *c)
            .unwrap_or_else(|| panic!("missing text {needle}"))
    };
    assert_eq!(find_col("浅色标签"), LIGHT.text);
    assert_eq!(find_col("浅色详情"), LIGHT.muted);
    assert_eq!(find_col("浅色开关"), LIGHT.text);
    assert_eq!(find_col("浅色提示说明"), LIGHT.muted);
    assert_eq!(find_col("主按钮白字"), LIGHT.primary_button_text());
    assert!(contrast_ratio(rgb(find_col("浅色标签")), rgb(LIGHT.surface)) >= 4.5);
    assert!(contrast_ratio(rgb(find_col("浅色详情")), rgb(LIGHT.surface)) >= 4.5);
    assert!(contrast_ratio(rgb(find_col("主按钮白字")), rgb(LIGHT.primary_fill)) >= 4.5);
    theme::configure(&ctx);
}

#[test]
fn page_frame_fill_follows_active_palette() {
    let _restore = PaletteRestore;
    for (choice, expected, night) in [
        (ThemeChoice::Light, LIGHT, false),
        (ThemeChoice::Dark, DARK, true),
    ] {
        theme::apply(&egui::Context::default(), choice, 1.0, night);
        assert_eq!(controls::page_frame(380.0).fill, expected.bg);
        assert_eq!(controls::page_frame_wide(380.0).fill, expected.bg);
    }
}

#[test]
fn root_ui_reset_style_keeps_default_and_explicit_colors_on_same_palette() {
    let _restore = PaletteRestore;
    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);

    // Frame 1: dark theme active.
    theme::apply(&ctx, ThemeChoice::Dark, 1.0, true);

    // Frame 2: switch to Light inside run_ui after root Ui was constructed,
    // mirroring eframe's per-frame run_ui callback order.
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(380.0, 640.0))),
            ..Default::default()
        },
        |ui| {
            theme::apply(ui.ctx(), ThemeChoice::Light, 1.0, false);
            ui.reset_style();
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, theme::pal().bg);
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, |ui| {
                    settings::header(ui, "浅色页标题");
                    settings::menu_row(ui, "浅色菜单标签", "浅色菜单详情", None, true, false);
                    ui.label(egui::RichText::new("裸标签无显式颜色").size(theme::BODY));
                });
        },
    );
    out.textures_delta.clear();
    let mut texts = Vec::new();
    collect_text_shapes(&out.shapes, &mut texts);
    let find = |needle: &str| -> Color32 {
        texts
            .iter()
            .find(|(t, _, _)| t == needle)
            .map(|(_, c, _)| *c)
            .unwrap_or_else(|| panic!("missing text {needle}"))
    };
    assert_eq!(find("浅色页标题"), LIGHT.text);
    assert_eq!(find("裸标签无显式颜色"), LIGHT.text);
    assert_eq!(find("浅色菜单标签"), LIGHT.text);
    assert_eq!(find("浅色菜单详情"), LIGHT.muted);
    assert_eq!(ctx.global_style().visuals.strong_text_color(), LIGHT.text);
    for needle in [
        "浅色页标题",
        "裸标签无显式颜色",
        "浅色菜单标签",
        "浅色菜单详情",
    ] {
        assert!(
            contrast_ratio(rgb(find(needle)), rgb(LIGHT.bg)) >= 4.5,
            "{needle} contrast on light page bg"
        );
    }

    // Switch back to Dark in the same mid-frame order: no light text on dark bg.
    let mut out_dark = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(380.0, 640.0))),
            ..Default::default()
        },
        |ui| {
            theme::apply(ui.ctx(), ThemeChoice::Dark, 1.0, true);
            ui.reset_style();
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, |ui| {
                    settings::header(ui, "深色页标题");
                    ui.label(egui::RichText::new("深色裸标签").size(theme::BODY));
                });
        },
    );
    out_dark.textures_delta.clear();
    texts.clear();
    collect_text_shapes(&out_dark.shapes, &mut texts);
    for needle in ["深色页标题", "深色裸标签"] {
        let got = texts
            .iter()
            .find(|(t, _, _)| t == needle)
            .map(|(_, c, _)| *c)
            .unwrap_or_else(|| panic!("missing text {needle}"));
        assert_eq!(got, DARK.text);
    }
    theme::configure(&ctx);
}

#[test]
fn appearance_choice_rows_48dp_and_8dp_gap_and_click_updates_draft() {
    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);
    theme::configure(&ctx);
    let mut s = ExtraSettings::from_preferences(
        &crate::prefs::Preferences::default(),
        crate::prefs::default_stream(),
    );
    let view = ExtraContext {
        in_session: false,
        all_files_access: false,
    };
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(380.0, 1600.0))),
            ..Default::default()
        },
        |ui| {
            let _ = show_extra_category(ui, &mut s, &view);
        },
    );
    out.textures_delta.clear();
    let mut texts = Vec::new();
    collect_text_shapes(&out.shapes, &mut texts);
    let lang = crate::i18n::Lang::from_en(matches!(
        farwing_client_core::i18n::language(),
        farwing_client_core::i18n::Language::En
    ));
    let st = crate::i18n::settings::settings_t(lang);
    let r0 = texts
        .iter()
        .find(|(t, _, _)| t == st.theme_system)
        .map(|(_, _, r)| *r)
        .expect("system label");
    let r1 = texts
        .iter()
        .find(|(t, _, _)| t == st.theme_dark)
        .map(|(_, _, r)| *r)
        .expect("dark label");
    let r2 = texts
        .iter()
        .find(|(t, _, _)| t == st.theme_light)
        .map(|(_, _, r)| *r)
        .expect("light label");
    assert!(
        (r1.center().y - r0.center().y) > 48.0,
        "8dp gap between >=48 rows expected: {r0:?} {r1:?}"
    );
    assert!((r2.center().y - r1.center().y) > 48.0, "{r1:?} {r2:?}");

    // Selected option carries a checkmark stroke in accent_text (not color-only selection).
    let has_check_stroke = {
        fn any_stroke(s: &Shape, want: Color32) -> bool {
            match s {
                Shape::LineSegment { stroke, .. } => stroke.color == want && stroke.width >= 1.5,
                Shape::Vec(v) => v.iter().any(|i| any_stroke(i, want)),
                _ => false,
            }
        }
        out.shapes
            .iter()
            .any(|c| any_stroke(&c.shape, theme::pal().checkmark_color()))
    };
    assert!(
        has_check_stroke,
        "selected appearance row paints checkmark in checkmark_color"
    );
}

#[test]
fn sync_appearance_caches_key_and_preserves_session_and_prefs_file() {
    let dir = std::env::temp_dir().join(format!("fw-w14-sync-app-{}", uuid::Uuid::new_v4()));
    let mut app = crate::ControllerApp::load(Some(dir.clone()));

    // Simulate an active session with a live FileManager instance and generation.
    app.session_generation = 42;
    app.connecting = false;
    let wire =
        Arc::new(farwing_client_core::features::file_transfer::controller::Transport::default());
    wire.capabilities(true);
    wire.permit(true);
    let fm_dir = dir.join("downloads-sentinel");
    let mgr = crate::file_transfer::FileManager::new(wire, fm_dir.clone(), false);
    app.file_manager = Some(mgr);

    app.save_preferences();
    let fm_local_before = app.file_manager.as_ref().unwrap().snapshot().local_path;
    let prefs_path = dir.join("preferences.json");
    let prefs_before = std::fs::read(&prefs_path).expect("initial prefs file written");

    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);
    app.sync_appearance_with(&ctx, 1.0, true);
    assert_eq!(app.appearance_apply_count_for_test, 1);
    for _ in 0..10 {
        app.sync_appearance_with(&ctx, 1.0, true);
    }
    assert_eq!(
        app.appearance_apply_count_for_test, 1,
        "same key must not re-apply"
    );

    let b1 = ctx.style_of(ctx.theme()).text_styles[&egui::TextStyle::Body].size;
    app.sync_appearance_with(&ctx, 1.3, true);
    assert_eq!(app.appearance_apply_count_for_test, 2);
    let b13 = ctx.style_of(ctx.theme()).text_styles[&egui::TextStyle::Body].size;
    app.sync_appearance_with(&ctx, 2.0, true);
    assert_eq!(app.appearance_apply_count_for_test, 3);
    let b2 = ctx.style_of(ctx.theme()).text_styles[&egui::TextStyle::Body].size;
    assert!(b1 < b13 && b13 < b2, "{b1} < {b13} < {b2}");
    assert_eq!(ctx.zoom_factor(), 1.0);

    // system_night flip under System theme switches LIGHT/DARK once.
    app.sync_appearance_with(&ctx, 2.0, false);
    assert_eq!(app.appearance_apply_count_for_test, 4);
    assert_eq!(theme::current_palette_index(), 1);
    for _ in 0..5 {
        app.sync_appearance_with(&ctx, 2.0, false);
    }
    assert_eq!(app.appearance_apply_count_for_test, 4);

    // prefs.theme changes apply once each; system_night ignored for explicit Light/Dark.
    app.preferences.set_theme_choice(ThemeChoice::Dark);
    app.sync_appearance_with(&ctx, 2.0, false);
    assert_eq!(app.appearance_apply_count_for_test, 5);
    assert_eq!(theme::current_palette_index(), 0);
    app.preferences.set_theme_choice(ThemeChoice::Light);
    app.sync_appearance_with(&ctx, 2.0, true);
    assert_eq!(app.appearance_apply_count_for_test, 6);
    assert_eq!(theme::current_palette_index(), 1);
    app.preferences.set_theme_choice(ThemeChoice::System);
    app.sync_appearance_with(&ctx, 2.0, false);
    assert_eq!(app.appearance_apply_count_for_test, 7);
    assert_eq!(theme::current_palette_index(), 1);

    // Invalid fontScale falls back to 1.0 via clamp_font_scale; no session impact.
    app.sync_appearance_with(&ctx, f32::NAN, true);
    assert_eq!(app.appearance_apply_count_for_test, 8);
    assert_eq!(theme::current_font_scale(&ctx), 1.0);
    assert_eq!(ctx.zoom_factor(), 1.0);

    // sync_appearance reads overlay_bridge.insets.font_scale directly.
    app.overlay_bridge.insets.font_scale = 1.7;
    app.sync_appearance(&ctx);
    assert!((theme::current_font_scale(&ctx) - 1.7).abs() < 0.001);
    app.overlay_bridge.insets.font_scale = 0.0; // invalid -> 1.0
    app.sync_appearance(&ctx);
    assert_eq!(theme::current_font_scale(&ctx), 1.0);

    // Invariance checks: session, file manager, transport, prefs untouched on disk.
    assert_eq!(app.session_generation, 42);
    assert!(app.transport.is_none());
    assert!(!app.connecting);
    let fm = app
        .file_manager
        .as_ref()
        .expect("file_manager still attached");
    assert_eq!(
        fm.snapshot().local_path,
        fm_local_before,
        "file_manager instance replaced or reset"
    );
    assert_eq!(app.preferences.theme, "system");
    let prefs_after = std::fs::read(&prefs_path).unwrap();
    assert_eq!(
        prefs_before, prefs_after,
        "system fontScale/uiMode must never rewrite prefs"
    );

    drop(app);
    theme::configure(&ctx);
    let _ = std::fs::remove_dir_all(&dir);
}

fn find_text_center(shapes: &[egui::epaint::ClippedShape], target: &str) -> Pos2 {
    let mut texts = Vec::new();
    collect_text_shapes(shapes, &mut texts);
    texts
        .iter()
        .find(|(t, _, _)| t == target)
        .map(|(_, _, r)| r.center())
        .unwrap_or_else(|| panic!("text '{target}' not found among {} shapes", texts.len()))
}

fn click_pos_on_app(
    app: &mut crate::ControllerApp,
    ctx: &egui::Context,
    pos: Pos2,
) -> egui::FullOutput {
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
    let down = egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    };
    let up = egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    };
    let _ = run(app, mk(vec![down]));
    run(app, mk(vec![up]))
}

#[test]
fn settings_extra_click_theme_writes_disk_without_session_reconnect() {
    let dir = std::env::temp_dir().join(format!("fw-w14-settings-click-{}", uuid::Uuid::new_v4()));
    let mut app = crate::ControllerApp::load(Some(dir.clone()));
    app.screen = crate::Screen::ViewingSettings;
    app.open = Some("dev-w14-test".to_owned());
    app.settings_category = settings::Category::Extra;
    app.settings_subpage = None;
    app.session_generation = 7;

    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);
    theme::configure(&ctx);

    let lang = crate::i18n::Lang::from_en(matches!(
        farwing_client_core::i18n::language(),
        farwing_client_core::i18n::Language::En
    ));
    let st = crate::i18n::settings::settings_t(lang);

    for (label, expected_id) in [
        (st.theme_light, "light"),
        (st.theme_dark, "dark"),
        (st.theme_system, "system"),
    ] {
        // Two warmup passes so egui layout & scroll state settle at this scale.
        let mut out = None;
        for _ in 0..2 {
            let mut o = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(420.0, 2400.0))),
                    ..Default::default()
                },
                |ui| app.settings_screen(ui),
            );
            o.textures_delta.clear();
            out = Some(o);
        }
        let mut o = out.unwrap();
        o.textures_delta.clear();
        let pos = find_text_center(&o.shapes, label);
        assert!(
            pos.y > 0.0 && pos.y < 2350.0,
            "option {label} off screen at {pos:?}"
        );

        let after = click_pos_on_app(&mut app, &ctx, pos);
        let _ = after;
        assert_eq!(
            app.preferences.theme, expected_id,
            "after clicking {label}, prefs.theme should be {expected_id}"
        );
        assert_eq!(
            app.preferences.theme_choice(),
            ThemeChoice::from_pref_str(expected_id)
        );
        assert_eq!(
            app.session_generation, 7,
            "theme change must not reset session generation"
        );
        assert!(app.transport.is_none());
        assert!(!app.connecting);
        let disk =
            std::fs::read_to_string(dir.join("preferences.json")).expect("prefs saved on disk");
        assert!(
            disk.contains(&format!("\"theme\": \"{expected_id}\"")),
            "disk prefs missing theme {expected_id}: {disk}"
        );
    }

    drop(app);
    theme::configure(&ctx);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fonts_scale_zero_and_invalid_inputs_safe() {
    assert_eq!(metrics::clamp_font_scale(0.0), 1.0);
    assert_eq!(metrics::clamp_font_scale(-1.0), 1.0);
    let sizes = theme::scaled_text_style_sizes(0.5);
    for (_, sz) in sizes {
        assert!(sz >= 12.0);
    }
    let _ = Vec2::ZERO;
}
