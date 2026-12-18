//! Drive the shared widgets with pointer events without a native window.
use egui::{Context, Event, PointerButton, Pos2, RawInput, Rect, Response, Ui, vec2};
use farwing_ui::{controls, hud, theme, viewer};

fn click(
    position: impl Fn(Rect) -> Pos2,
    mut widget: impl FnMut(&mut Ui) -> (Response, bool),
) -> (bool, bool) {
    let ctx = Context::default();
    theme::configure(&ctx);
    let mut result = (Rect::NOTHING, false, false);
    let mut frame = |events| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 600.))),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let (response, action) = widget(ui);
            result = (response.rect, response.clicked(), action);
        });
        // This test has no renderer to upload the font atlas.
        output.textures_delta.clear();
        result
    };
    // Floating windows measure themselves before they settle at their anchor.
    frame(vec![]);
    let pos = position(frame(vec![]).0);
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    frame(vec![Event::PointerMoved(pos), button(true)]);
    let (_, clicked, action) = frame(vec![button(false)]);
    (clicked, action)
}

#[test]
fn closing_a_virtual_display_is_distinct_from_selecting_the_tab() {
    let tab =
        |ui: &mut Ui| viewer::screen_tab(ui, "Display", true, false, true, Some("Close"), false);
    assert!(click(|r| r.left_center() + vec2(16., 0.), tab).1);
    assert_eq!(click(|r| r.center(), tab), (true, false));
    assert_eq!(
        click(
            |r| r.left_center() + vec2(16., 0.),
            |ui| { viewer::screen_tab(ui, "Camera", false, false, false, None, true) }
        ),
        (true, false)
    );
}

#[test]
fn disabled_menu_entries_do_not_accept_clicks() {
    for enabled in [false, true] {
        let (clicked, _) = click(
            |r| r.center(),
            |ui| {
                (
                    controls::menu_row(ui, "Quality", "HD", Some(true), enabled, false),
                    false,
                )
            },
        );
        assert_eq!(clicked, enabled);
    }
}

#[test]
fn compact_performance_does_not_block_clicks_on_the_picture() {
    let text = std::cell::Cell::new(Rect::NOTHING);
    let (clicked, _) = click(
        |picture| {
            let pos = text.get().center();
            assert!(picture.contains(pos));
            pos
        },
        |ui| {
            let response = ui.allocate_rect(ui.max_rect(), egui::Sense::click());
            hud::compact(ui.ctx(), "Performance", [0., 0.], true, |ui| {
                for value in ["P2P", "30 fps", "1 Mbps", "HD"] {
                    hud::line(ui, value, egui::Color32::WHITE);
                }
                text.set(ui.min_rect());
            });
            // Native hit testing also checks the layer at the pointer.
            if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                assert!(
                    ui.ctx()
                        .layer_id_at(pos)
                        .is_none_or(|layer| layer.order == egui::Order::Background)
                );
            }
            (response, false)
        },
    );
    assert!(clicked);
}
