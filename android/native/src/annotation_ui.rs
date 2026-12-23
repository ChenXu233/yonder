//! Annotation toolbar and overlay (owned by tools workstream).
//!
//! Pure egui painting and pointer input on top of [`AnnotationTool`]. Intended
//! to run inside a foreground `egui::Area` covering the picture rect so drawing
//! touches never reach the remote mouse input path.

use crate::annotation::{AnnotationTool, DrawMode, Point, stroke_screen_points, to_remote_point};
use crate::ui::theme;
use crate::ui::theme::pal;
use egui::{Color32, Id, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, vec2};
use std::time::Duration;

const COLOR_CHOICES: [(&str, u32); 6] = [
    ("红", 0xFFFF4444),
    ("蓝", 0xFF4488FF),
    ("绿", 0xFF44DD77),
    ("黄", 0xFFFFD84D),
    ("白", 0xFFFFFFFF),
    ("黑", 0xFF222222),
];

const WIDTH_CHOICES: [(&str, f32); 3] = [("细", 2.0), ("中", 4.0), ("粗", 8.0)];

/// Converts wire `0xAARRGGBB` (straight alpha) to an egui color.
pub fn argb_to_color32(argb: u32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        ((argb >> 16) & 0xff) as u8,
        ((argb >> 8) & 0xff) as u8,
        (argb & 0xff) as u8,
        ((argb >> 24) & 0xff) as u8,
    )
}

/// Paints the active whiteboard background (when `annotation_board_color` is
/// `Some`), all committed strokes on `screen_id` at host-equivalent scaled
/// width, and the local in-progress preview ink.
pub fn paint_strokes(ui: &Ui, target: Rect, tool: &AnnotationTool, screen_id: i32) {
    if !(target.width() > 0.0 && target.height() > 0.0)
        || !target.width().is_finite()
        || !target.height().is_finite()
    {
        return;
    }
    let state = tool.snapshot();
    let handle = tool.handle();
    let painter = ui.painter().with_clip_rect(target);

    if let Some([r, g, b]) = handle.annotation_board_color(screen_id) {
        painter.rect_filled(target, 0.0, Color32::from_rgb(r, g, b));
    }

    // Same scale `StreamControlHandle` computes for rendered width; the
    // native host renderer draws `(style.width * scale).max(1.0)` px wide.
    let raw_scale = handle.annotation_line_scale(screen_id, target.width());
    let scale = if raw_scale.is_finite() && raw_scale > 0.0 {
        raw_scale
    } else {
        1.0
    };

    for stroke in handle.annotation_strokes(screen_id) {
        let line_w = (stroke.style.width * scale).max(1.0);
        paint_ink(
            &painter,
            target,
            &stroke.points,
            line_w,
            argb_to_color32(stroke.style.argb),
        );
    }

    let preview = tool.preview_points(screen_id);
    if !preview.is_empty() {
        let line_w = (state.width * scale).max(1.0);
        paint_ink(
            &painter,
            target,
            &preview,
            line_w,
            argb_to_color32(state.color_argb),
        );
    }

    if state.toggling || state.busy || tool.is_drawing() {
        ui.ctx().request_repaint_after(Duration::from_millis(16));
    }
}

fn paint_ink(painter: &egui::Painter, target: Rect, points: &[Point], line_w: f32, color: Color32) {
    if points.is_empty() {
        return;
    }
    let raw = stroke_screen_points(target, points);
    // Drop exact/duplicate consecutive vertices (e.g. triplicated shape
    // corners) so polylines never carry zero-length segments.
    let mut pts: Vec<Pos2> = Vec::with_capacity(raw.len());
    for p in raw {
        if !p.x.is_finite() || !p.y.is_finite() {
            continue;
        }
        let duplicate = pts
            .last()
            .is_some_and(|last| (last.x - p.x).abs() < 1e-3 && (last.y - p.y).abs() < 1e-3);
        if !duplicate {
            pts.push(p);
        }
    }
    match pts.len() {
        0 => {}
        1 => {
            painter.circle_filled(pts[0], (line_w * 0.5).max(0.5), color);
        }
        _ => {
            painter.add(Shape::line(pts, Stroke::new(line_w, color)));
        }
    }
}

fn rgb_of_color32(c: Color32) -> [u8; 3] {
    [c.r(), c.g(), c.b()]
}

fn color32_of_rgb(rgb: [u8; 3]) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

fn swatch_rgb(argb: u32) -> [u8; 3] {
    [
        ((argb >> 16) & 0xff) as u8,
        ((argb >> 8) & 0xff) as u8,
        (argb & 0xff) as u8,
    ]
}

#[allow(clippy::too_many_arguments)]
fn ann_tool_button(
    ui: &mut Ui,
    size: egui::Vec2,
    label: &str,
    a11y_label: &str,
    selected: bool,
    enabled: bool,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        size,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, selected, a11y_label)
    });
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let p = pal();
    let fill = if selected {
        p.selection
    } else if response.hovered() && enabled {
        p.hover
    } else {
        p.surface
    };
    ui.painter().rect_filled(rect, theme::CONTROL_RADIUS, fill);
    ui.painter().rect_stroke(
        rect,
        theme::CONTROL_RADIUS,
        Stroke::new(
            if selected { 1.5 } else { 1.0 },
            if selected { p.border_focus } else { p.line },
        ),
        egui::StrokeKind::Inside,
    );
    if selected {
        let ck = Stroke::new(2.0, p.checkmark_color());
        let cy = rect.top() + 9.0;
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() + 4.0, cy),
                egui::pos2(rect.left() + 7.0, cy + 3.0),
            ],
            ck,
        );
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() + 7.0, cy + 3.0),
                egui::pos2(rect.left() + 12.0, cy - 3.0),
            ],
            ck,
        );
    }
    let t_left = rect.left() + if selected { 15.0 } else { 5.0 };
    let t_w = (rect.right() - 5.0 - t_left).max(6.0);
    let text_color = if enabled { p.text } else { p.muted };
    let mut job = egui::text::LayoutJob::simple_singleline(
        label.to_owned(),
        egui::FontId::proportional(theme::TINY.max(12.0)),
        text_color,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(t_w);
    let galley = ui.painter().layout_job(job);
    let gx = t_left + ((t_w - galley.size().x) * 0.5).max(0.0);
    ui.painter().with_clip_rect(rect).galley(
        egui::pos2(gx, rect.center().y - galley.size().y * 0.5),
        galley,
        text_color,
    );
    if response.clicked() && enabled {
        true
    } else {
        false
    }
}

/// Draws touch-friendly drawing controls into `ui` (all targets >=48x48 dp,
/// adjacent independent targets separated by >=8 dp, selected swatch marked by
/// a high-contrast checkmark plus visible color-name text). Returns `true` when
/// 「退出画笔」 is clicked (the caller disables annotation and restores
/// control if desired).
pub fn paint_draw_toolbar(ui: &mut Ui, tool: &AnnotationTool) -> bool {
    let state = tool.snapshot();
    let mut exit = false;
    let lang_en = crate::native_fields::lang_en(ui.ctx());
    let lang = crate::i18n::Lang::from_en(lang_en);
    let color_names = crate::i18n::viewer::annotation_color_names(lang);
    let max_toolbar_w = (ui.ctx().input(|i| i.viewport_rect().width()) - 56.0).max(220.0);

    ui.vertical(|ui| {
        ui.set_max_width(max_toolbar_w);
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);

        // Row group 1: 6 color swatches (48x48, checkmark when selected) and widths (48x48).
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for (idx, (name, argb)) in COLOR_CHOICES.iter().enumerate() {
                let selected = state.color_argb == *argb;
                let size = vec2(48.0, 48.0);
                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                let a11y = color_names.get(idx).copied().unwrap_or(name);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, a11y)
                });
                if ui.is_rect_visible(rect) {
                    let p = pal();
                    let rgb = swatch_rgb(*argb);
                    ui.painter()
                        .rect_filled(rect, theme::CONTROL_RADIUS, argb_to_color32(*argb));
                    let border = if selected {
                        Stroke::new(2.5, p.border_focus)
                    } else {
                        let bc = crate::contrast::swatch_border_color(
                            rgb,
                            rgb_of_color32(p.surface),
                            rgb_of_color32(p.muted),
                        );
                        Stroke::new(1.0, color32_of_rgb(bc))
                    };
                    ui.painter().rect_stroke(
                        rect,
                        theme::CONTROL_RADIUS,
                        border,
                        egui::StrokeKind::Inside,
                    );
                    if selected {
                        let ck_rgb = crate::contrast::annotation_check_mark(rgb);
                        let ck_col = color32_of_rgb(ck_rgb);
                        let ck = Stroke::new(3.0, ck_col);
                        let c = rect.center();
                        ui.painter()
                            .line_segment([c + vec2(-9.0, 0.5), c + vec2(-2.5, 7.0)], ck);
                        ui.painter()
                            .line_segment([c + vec2(-2.5, 7.0), c + vec2(10.0, -7.0)], ck);
                    }
                }
                if response.clicked() {
                    tool.set_style(*argb, state.width);
                }
            }
            for (label, width) in WIDTH_CHOICES {
                let selected = (state.width - width).abs() < 0.25;
                if ann_tool_button(ui, vec2(48.0, 48.0), label, label, selected, true) {
                    tool.set_style(state.color_argb, width);
                }
            }
        });

        // Visible current color name (non-color-only selection cue, AA on surface).
        let sel_idx = COLOR_CHOICES
            .iter()
            .position(|(_, argb)| *argb == state.color_argb)
            .unwrap_or(0);
        let cname = color_names
            .get(sel_idx)
            .copied()
            .unwrap_or(COLOR_CHOICES[sel_idx].0);
        let prefix = if lang_en {
            "Color: "
        } else {
            "当前颜色："
        };
        ui.label(
            RichText::new(format!("{prefix}{cname}"))
                .size(theme::SMALL)
                .color(pal().text),
        );

        // Row group 2: modes, history, clear and exit — all >=48dp tall, 8dp gaps.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for mode in DrawMode::ALL {
                let selected = state.mode == mode;
                if ann_tool_button(
                    ui,
                    vec2(56.0, 48.0),
                    mode.label(),
                    mode.label(),
                    selected,
                    true,
                ) {
                    tool.set_mode(mode);
                }
            }
            if ann_tool_button(ui, vec2(52.0, 48.0), "撤销", "撤销", false, state.can_undo) {
                let _ = tool.undo();
            }
            if ann_tool_button(ui, vec2(52.0, 48.0), "重做", "重做", false, state.can_redo) {
                let _ = tool.redo();
            }
            if ann_tool_button(
                ui,
                vec2(52.0, 48.0),
                "清空",
                "清空",
                false,
                state.enabled && !state.busy,
            ) {
                let _ = tool.clear();
            }
            if ann_tool_button(ui, vec2(88.0, 48.0), "退出画笔", "退出画笔", false, true) {
                exit = true;
            }
        });

        if state.toggling {
            ui.label(
                RichText::new(if lang_en {
                    "Switching pen…"
                } else {
                    "正在切换画笔…"
                })
                .size(theme::SMALL)
                .color(pal().reason_text()),
            );
        }
        if !state.supported {
            ui.label(
                RichText::new(if lang_en {
                    "This host does not support annotation"
                } else {
                    "当前主机不支持协作标注"
                })
                .size(theme::SMALL)
                .color(pal().amber),
            );
        }
        if let Some(err) = state.error.as_deref() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                let close_w = 52.0;
                let label_w = (ui.available_width() - close_w - 8.0).max(48.0);
                ui.allocate_ui_with_layout(
                    vec2(label_w, 48.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.spacing_mut().interact_size.y = 0.0;
                        ui.add(
                            egui::Label::new(
                                RichText::new(err).size(theme::SMALL).color(pal().red),
                            )
                            .truncate(),
                        );
                    },
                );
                if ann_tool_button(ui, vec2(close_w, 48.0), "关闭", "关闭", false, true) {
                    tool.take_error();
                }
            });
        }
    });

    exit
}

/// Handles single-pointer drawing over `target` (already in screen
/// coordinates). The caller puts this inside a foreground `egui::Area`
/// positioned at `target.min` with size `target.size()` so touches on the
/// picture go to drawing and not to remote mouse control. Eraser erases on
/// press and on every drag position via `AnnotationTool::erase_at`.
pub fn handle_draw_area(ui: &Ui, target: Rect, tool: &AnnotationTool, screen_id: i32) {
    let response = ui.interact(
        target,
        Id::new("yonder-annotation-canvas"),
        Sense::click_and_drag(),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }

    let snap = tool.handle().annotation_snapshot();
    let ready = target.width().is_finite()
        && target.height().is_finite()
        && target.width() > 0.0
        && target.height() > 0.0
        && snap.enabled
        && !snap.toggling
        && !snap.uncertain
        && !snap.board_busy;
    if !ready {
        if tool.is_drawing() {
            tool.cancel_stroke();
        }
        return;
    }

    let ctx = ui.ctx();
    let my_layer = ui.layer_id();
    let events = ctx.input(|i| i.events.clone());
    for event in events {
        match event {
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                ..
            } => {
                // Reject only when another layer at or above our canvas layer
                // covers pos (e.g. the toolbar Window in Foreground). Layers
                // below us (Background/Middle) or ctx.layer_id_at lagging to
                // Background must not block presses on our canvas.
                let layer_ok = match ctx.layer_id_at(pos) {
                    Some(top) => {
                        !(top.order > my_layer.order
                            || (top.order == my_layer.order && top != my_layer))
                    }
                    None => true,
                };
                if target.contains(pos) && layer_ok {
                    if let Some(p) = to_remote_point(target, pos) {
                        let _ = tool.begin(screen_id, p.x, p.y);
                    }
                }
            }
            egui::Event::PointerMoved(pos) if tool.is_drawing() => {
                // Clamp into the picture like desktop's constrain, so a
                // finger drifting slightly into letterbox keeps drawing on
                // the edge instead of dropping points.
                let clamped = target.clamp(pos);
                if let Some(p) = to_remote_point(target, clamped) {
                    let _ = tool.update(p.x, p.y);
                }
            }
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                ..
            } if tool.is_drawing() => {
                let clamped = target.clamp(pos);
                if let Some(p) = to_remote_point(target, clamped) {
                    let _ = tool.update(p.x, p.y);
                }
                tool.finish();
            }
            egui::Event::PointerGone => {
                // Touch cancel (TouchPhase::Cancelled) arrives only as
                // PointerGone, so this is essential to avoid leaked strokes.
                if tool.is_drawing() {
                    tool.cancel_stroke();
                }
            }
            egui::Event::Key {
                key: egui::Key::Escape,
                pressed: true,
                ..
            } => {
                if tool.is_drawing() {
                    tool.cancel_stroke();
                }
            }
            _ => {}
        }
    }

    // Safety net: no stroke may survive with the pointer no longer down.
    if tool.is_drawing() && !ctx.input(|i| i.pointer.any_down()) {
        tool.cancel_stroke();
    }
    if tool.is_drawing() {
        ctx.request_repaint_after(Duration::from_millis(16));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation::AnnotationTool;
    use farwing_client_core::diagnostics::performance::PerformanceMonitor;
    use farwing_client_core::features::stream_control::controller::handle::{
        ControlEndpoints, OutgoingControlMessage, StreamControlHandle,
    };
    use farwing_client_core::features::stream_control::wire;
    use farwing_client_core::media::{ConnectionMediaOptions, LocalDisplayInfo};
    use farwing_client_core::protocol::annotation::{self as ann, Op};
    use farwing_client_core::protocol::peer::{self, channel, feature};

    struct Session {
        handle: StreamControlHandle,
        outgoing: tokio::sync::mpsc::UnboundedReceiver<OutgoingControlMessage>,
        _replies: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    }

    fn enabled_session() -> (Session, AnnotationTool) {
        let profile = ConnectionMediaOptions::default()
            .resolve(LocalDisplayInfo::FALLBACK)
            .unwrap();
        let (handle, outgoing, replies) = StreamControlHandle::new(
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
            .unwrap();
        handle
            .handle_protocol_message(&wire::push(wire::SessionBody::Displays(wire::Displays {
                revision: 1,
                active: 7,
                displays: vec![wire::Display {
                    id: 7,
                    width: 1920,
                    height: 1080,
                    track: 0,
                    primary: true,
                    scale: 100,
                    ..Default::default()
                }],
            })))
            .unwrap();
        let mut s = Session {
            handle,
            outgoing,
            _replies: replies,
        };
        let tool = AnnotationTool::new(s.handle.clone());
        tool.set_enabled(true).unwrap();
        pump_acks(&mut s);
        (s, tool)
    }

    fn pump_acks(s: &mut Session) -> Vec<Op> {
        let mut ops = Vec::new();
        for _ in 0..64 {
            s.handle.annotation_tick();
            let mut drained = 0usize;
            while let Ok(msg) = s.outgoing.try_recv() {
                drained += 1;
                let Ok((header, _)) = peer::decode(&msg.payload) else {
                    continue;
                };
                match header.frame_type() {
                    Some(peer::FrameType::Annotation) => {
                        let received = ann::decode(&msg.payload)
                            .unwrap()
                            .expect("annotation frame");
                        if let Ok(body) = &received.body
                            && let Some(op) = &body.op
                        {
                            ops.push(op.clone());
                        }
                        s.handle
                            .handle_protocol_message(&ann::response(received.request_id, Ok(())))
                            .unwrap();
                    }
                    Some(peer::FrameType::Session) => {
                        // SESSION stream/turn requests also share outgoing;
                        // ACK them like a host so nothing stays pending.
                        if let Some(received) = wire::decode(&msg.payload).unwrap() {
                            s.handle
                                .handle_protocol_message(&wire::answer(received.request_id, Ok(())))
                                .unwrap();
                        }
                    }
                    _ => {}
                }
            }
            if drained == 0 {
                break;
            }
        }
        ops
    }

    fn button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn canvas_frame(
        ctx: &egui::Context,
        target: Rect,
        tool: &AnnotationTool,
        screen_id: i32,
        events: Vec<egui::Event>,
        with_toolbar: bool,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            focused: true,
            events,
            ..Default::default()
        };
        let mut frame = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx();
            let _ = egui::Area::new(Id::new("test-canvas-area"))
                .order(egui::Order::Foreground)
                .fixed_pos(target.min)
                .movable(false)
                .show(ctx, |ui| {
                    ui.allocate_exact_size(target.size(), Sense::hover());
                    paint_strokes(ui, target, tool, screen_id);
                    handle_draw_area(ui, target, tool, screen_id);
                });
            if with_toolbar {
                let _ = egui::Window::new("标注工具")
                    .order(egui::Order::Foreground)
                    .title_bar(false)
                    .resizable(false)
                    .collapsible(false)
                    .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -8.0))
                    .show(ctx, |ui| {
                        let _ = paint_draw_toolbar(ui, tool);
                    });
            }
        });
        frame.textures_delta.clear();
        frame
    }

    fn press(p: Pos2) -> Vec<egui::Event> {
        vec![egui::Event::PointerMoved(p), button(p, true)]
    }

    fn release(p: Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(p),
            button(p, false),
            egui::Event::PointerGone,
        ]
    }

    #[tokio::test]
    async fn canvas_pointer_flow_draws_pen_and_shapes_and_cancels_on_gone() {
        let (mut s, tool) = enabled_session();
        let ctx = egui::Context::default();
        let target = Rect::from_min_size(egui::pos2(40.0, 30.0), vec2(400.0, 240.0));

        // Two warm-up frames: first Area sizing pass, then visible widget
        // registration so egui's hit-test covers the canvas on the press frame.
        canvas_frame(&ctx, target, &tool, 7, Vec::new(), true);
        canvas_frame(&ctx, target, &tool, 7, Vec::new(), true);

        // Pen stroke through real pointer events.
        let a = egui::pos2(80.0, 80.0);
        let b = egui::pos2(140.0, 120.0);
        let c = egui::pos2(200.0, 160.0);
        canvas_frame(&ctx, target, &tool, 7, press(a), true);
        assert!(
            tool.is_drawing(),
            "press inside canvas must start pen stroke"
        );
        assert_eq!(tool.preview_points(7).len(), 1);

        canvas_frame(
            &ctx,
            target,
            &tool,
            7,
            vec![egui::Event::PointerMoved(b)],
            true,
        );
        assert_eq!(tool.preview_points(7).len(), 2);

        let frame = canvas_frame(&ctx, target, &tool, 7, release(c), true);
        assert!(!tool.is_drawing());
        assert!(tool.preview_points(7).is_empty());
        assert!(!frame.shapes.is_empty());
        pump_acks(&mut s);
        assert_eq!(s.handle.annotation_strokes(7).len(), 1);

        // Tapping once (press+release without move) draws a dot stroke.
        canvas_frame(&ctx, target, &tool, 7, press(a), true);
        canvas_frame(&ctx, target, &tool, 7, release(a), true);
        pump_acks(&mut s);
        let strokes = s.handle.annotation_strokes(7);
        assert_eq!(strokes.len(), 2);
        assert_eq!(strokes[1].points.len(), 1);

        // Shape commits on release.
        tool.set_mode(DrawMode::Rect);
        canvas_frame(&ctx, target, &tool, 7, press(a), true);
        canvas_frame(
            &ctx,
            target,
            &tool,
            7,
            vec![egui::Event::PointerMoved(c)],
            true,
        );
        canvas_frame(&ctx, target, &tool, 7, release(c), true);
        pump_acks(&mut s);
        assert_eq!(s.handle.annotation_strokes(7).len(), 3);
        assert_eq!(s.handle.annotation_strokes(7)[2].points.len(), 15);

        // PointerGone mid-shape cancels without committing.
        tool.set_mode(DrawMode::Ellipse);
        canvas_frame(&ctx, target, &tool, 7, press(a), true);
        assert!(tool.is_drawing());
        canvas_frame(&ctx, target, &tool, 7, vec![egui::Event::PointerGone], true);
        assert!(!tool.is_drawing());
        pump_acks(&mut s);
        assert_eq!(s.handle.annotation_strokes(7).len(), 3);

        // Press outside target while idle must not start a stroke.
        let outside = egui::pos2(600.0, 100.0);
        canvas_frame(&ctx, target, &tool, 7, press(outside), true);
        assert!(!tool.is_drawing(), "press outside target must be ignored");

        // Release outside target while drawing still finishes cleanly.
        tool.set_mode(DrawMode::Pen);
        canvas_frame(&ctx, target, &tool, 7, press(a), true);
        assert!(tool.is_drawing());
        canvas_frame(&ctx, target, &tool, 7, release(outside), true);
        assert!(
            !tool.is_drawing(),
            "release outside target must finish stroke"
        );
        pump_acks(&mut s);

        // Safety net: a local gesture active while pointer has no button down
        // is cancelled on the next frame instead of leaking a stroke.
        tool.begin(7, 0.2, 0.2).unwrap();
        assert!(tool.is_drawing());
        canvas_frame(&ctx, target, &tool, 7, Vec::new(), true);
        assert!(
            !tool.is_drawing(),
            "safety net must clean idle-pointer stroke"
        );
        pump_acks(&mut s);
    }

    #[tokio::test]
    async fn press_on_overlapping_foreground_overlay_is_ignored() {
        let (mut s, tool) = enabled_session();
        let ctx = egui::Context::default();
        let target = Rect::from_min_size(egui::pos2(40.0, 30.0), vec2(400.0, 240.0));
        let overlay = Rect::from_min_size(egui::pos2(60.0, 50.0), vec2(120.0, 80.0));

        let render = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                focused: true,
                events,
                ..Default::default()
            };
            let mut frame = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx();
                let _ = egui::Area::new(Id::new("overlay-test-canvas"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(target.min)
                    .movable(false)
                    .show(ctx, |ui| {
                        ui.allocate_exact_size(target.size(), Sense::hover());
                        handle_draw_area(ui, target, &tool, 7);
                    });
                // Shown after the canvas in Foreground so its layer sits above.
                let _ = egui::Area::new(Id::new("above-foreground-overlay"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(overlay.min)
                    .movable(false)
                    .show(ctx, |ui| {
                        ui.allocate_exact_size(overlay.size(), Sense::click());
                        ui.painter()
                            .rect_filled(overlay, 4.0, Color32::from_rgb(30, 35, 45));
                    });
            });
            frame.textures_delta.clear();
        };

        // Warm up past first-frame sizing passes and settle area ordering.
        for _ in 0..3 {
            render(Vec::new());
        }

        // Covered by the Foreground overlay layer -> ignored.
        let on_overlay = overlay.center();
        render(press(on_overlay));
        assert!(
            !tool.is_drawing(),
            "press on above Foreground layer must not start canvas stroke"
        );

        // Inside target, outside the overlay -> draws.
        let free_pos = egui::pos2(250.0, 150.0);
        render(press(free_pos));
        assert!(
            tool.is_drawing(),
            "press on uncovered canvas part must start stroke"
        );
        render(release(free_pos));
        assert!(!tool.is_drawing());
        pump_acks(&mut s);
    }

    #[tokio::test]
    async fn board_background_and_strokes_paint_shapes() {
        let (mut s, tool) = enabled_session();
        tool.handle()
            .annotation_board(tool.owner(), 7, Some([240, 244, 248]))
            .unwrap();
        pump_acks(&mut s);
        assert_eq!(s.handle.annotation_board_color(7), Some([240, 244, 248]));

        // Dot + polyline + single-point dot from handle.
        tool.begin(7, 0.1, 0.1).unwrap();
        tool.finish();
        tool.begin(7, 0.3, 0.3).unwrap();
        tool.update(0.5, 0.5).unwrap();
        tool.finish();
        pump_acks(&mut s);
        assert_eq!(s.handle.annotation_strokes(7).len(), 2);

        let ctx = egui::Context::default();
        let target = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(400.0, 225.0));
        let frame = canvas_frame(&ctx, target, &tool, 7, Vec::new(), true);
        // At least background rect + dot circle + polyline path.
        assert!(
            frame.shapes.len() >= 3,
            "expected painted shapes, got {}",
            frame.shapes.len()
        );

        let c = argb_to_color32(0x80FF4411);
        assert_eq!(c.a(), 0x80);
        assert_eq!(argb_to_color32(0xFFFF4444), Color32::from_rgb(255, 68, 68));
    }
}
