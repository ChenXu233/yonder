//! The viewing settings page: what this phone asks the host to send.
//!
//! The desktop's viewer menu (`src/features/stream_control/settings.rs`) is the
//! reference — the same tiers, the same "what gives way on a weak network"
//! choice and the same custom bitrate — laid out as a page instead of a menu so
//! it fits a finger. The page edits the protocol's own [`StreamSettings`], the
//! value the offer carries and the settings file keeps, so a change made here
//! reaches the host in a `StreamRequest` without a translation step.

use egui::RichText;

use super::controls;
use super::icons::Icon;
use super::theme::{self, MUTED, SMALL, TEXT};
use super::transport::{Model, Tier, Weak};
use crate::prefs::FOLLOW_SCREEN_FPS;

/// What the page asked for.
#[derive(Default, PartialEq, Eq)]
pub struct SettingsAction {
    pub back: bool,
    /// The link was asked for: the caller puts it on the clipboard.
    pub copy_link: bool,
}

/// Frame rate shortcuts. Only zero means "follow the screen".
const FRAME_RATES: [u32; 5] = [0, 30, 60, 90, 144];

/// The custom bitrates the page shows: coarse enough to tap, all values the
/// desktop's menu offers (Mbps).
pub fn bitrate_shortlist() -> [u32; 6] {
    [5, 10, 20, 50, 100, 200]
}

/// The settings page's fixed header: back on the left, the title on the right.
pub fn header(ui: &mut egui::Ui, title: &str) -> SettingsAction {
    let mut action = SettingsAction::default();
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), theme::CONTROL_HEIGHT + 8.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            if controls::back_button(ui, "返回").clicked() {
                action.back = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(title).size(theme::SECTION).strong());
            });
        },
    );
    ui.add_space(4.0);
    action
}

/// One choice in a grid: the tap target, its fill and its label.
fn choice_cell(ui: &mut egui::Ui, width: f32, label: &str, picked: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(width, theme::CONTROL_HEIGHT),
        egui::Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, picked, label)
    });
    if ui.is_rect_visible(rect) {
        let fill = if picked {
            theme::ACCENT
        } else if response.hovered() || response.is_pointer_button_down_on() {
            theme::HOVER
        } else {
            theme::SURFACE
        };
        ui.painter().rect_filled(rect, theme::CONTROL_RADIUS, fill);
        ui.painter().rect_stroke(
            rect,
            theme::CONTROL_RADIUS,
            egui::Stroke::new(1.0, if picked { theme::ACCENT } else { theme::LINE }),
            egui::StrokeKind::Inside,
        );
        let color = if picked { egui::Color32::WHITE } else { TEXT };
        let galley = ui.painter().layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(theme::BODY),
            color,
        );
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, color);
    }
    response
}

/// Two choices per row, so a six-tier list is three thumb-reachable rows.
fn grid<T: Copy + PartialEq>(ui: &mut egui::Ui, options: &[(T, &str)], chosen: T) -> Option<T> {
    let mut tapped = None;
    let gap = ui.spacing().item_spacing.x;
    let width = (ui.available_width() - gap) / 2.0;
    ui.horizontal_wrapped(|ui| {
        for (value, label) in options {
            if choice_cell(ui, width, label, *value == chosen).clicked() && *value != chosen {
                tapped = Some(*value);
            }
        }
    });
    tapped
}

/// A tap opens the editor, leaving swipes to the surrounding scroll area.
/// Only committed changes are saved and sent to the host.
fn rate_editor(
    ui: &mut egui::Ui,
    value: &mut u32,
    range: std::ops::RangeInclusive<u32>,
    unit: &'static str,
) {
    let (min, max) = (*range.start(), *range.end());
    ui.horizontal(|ui| {
        let side = theme::CONTROL_HEIGHT;
        let width = (ui.available_width() - 2.0 * (side + ui.spacing().item_spacing.x)).max(side);
        ui.spacing_mut().button_padding.x = 8.0;
        let step = |label: &'static str| egui::Button::new(label).min_size(egui::Vec2::splat(side));
        let less = ui.add_enabled(*value > min, step("−")).clicked();

        let id = ui.make_persistent_id(unit);
        let label = if min == 0 && *value == 0 {
            "跟随屏幕".to_owned()
        } else {
            format!("{value}{unit}")
        };
        if let Some(mut draft) = ui.data_mut(|data| data.remove_temp::<String>(id)) {
            let field = controls::field(&mut draft, &label)
                .id(id)
                .horizontal_align(egui::Align::Center);
            let response = ui.add_sized([width, side], field);
            if ui.memory(|memory| memory.has_focus(id)) {
                ui.data_mut(|data| data.insert_temp(id, draft));
            } else if response.lost_focus()
                && let Ok(number) = draft.trim().parse::<u32>()
            {
                *value = number.clamp(min, max);
            }
        } else if ui
            .add_sized([width, side], egui::Button::new(label))
            .clicked()
        {
            ui.data_mut(|data| data.insert_temp(id, String::new()));
            ui.memory_mut(|memory| memory.request_focus(id));
        }
        let more = ui.add_enabled(*value < max, step("+")).clicked();
        if less || more {
            *value = value
                .saturating_add_signed(if less { -1 } else { 1 })
                .clamp(min, max);
        }
    });
}

fn rate_presets(ui: &mut egui::Ui, value: &mut u32, choices: &[u32], max: u32) {
    ui.horizontal_wrapped(|ui| {
        let gap = 6.0;
        ui.spacing_mut().item_spacing.x = gap;
        let available = ui.available_width() + gap;
        let columns = if available >= choices.len() as f32 * (theme::CONTROL_HEIGHT + gap) {
            choices.len()
        } else {
            3
        };
        let width = (available / columns as f32 - gap)
            .floor()
            .max(theme::CONTROL_HEIGHT);
        for &preset in choices.iter().filter(|&&preset| preset <= max) {
            let label = if preset == 0 {
                "自动".to_owned()
            } else {
                preset.to_string()
            };
            if choice_cell(ui, width, &label, preset == *value).clicked() {
                *value = preset;
            }
        }
    });
}

/// What the page shows that it does not edit: the device the choices are saved
/// for, what the host reports it is actually sending, and the link this setup
/// becomes.
#[derive(Default)]
pub struct Context<'a> {
    pub device: &'a str,
    /// The tier the host reports it encodes, so an automatic choice does not
    /// look like it did nothing.
    pub effective: Option<Tier>,
    pub effective_fps: Option<u32>,
    /// The protocol's custom-bitrate ceiling, Mbps.
    pub max_mbps: u32,
    /// Why the last change was refused; empty when it went through.
    pub error: String,
    /// `farwing://` link equivalent to the choices on screen.
    pub link: String,
    /// What the last copy did, or why it could not; empty before the first.
    pub copy_note: String,
}

/// The page's body. `model` is edited in place.
///
/// Every section is a heading, an optional one-line readout beside it, and the
/// choices. Nothing explains itself in a paragraph: on a phone the words under
/// a card cost more room than the controls above them, and the same facts are
/// either evident from the label or live from the host.
pub fn body(ui: &mut egui::Ui, model: &mut Model, view: &Context<'_>) -> SettingsAction {
    let mut action = SettingsAction::default();
    let Context {
        device,
        effective,
        effective_fps,
        max_mbps,
        error,
        link,
        copy_note,
    } = view;
    let (effective, effective_fps, max_mbps) = (*effective, *effective_fps, (*max_mbps).max(1));
    if !error.is_empty() {
        controls::banner(ui, Icon::Alert, error, theme::RED);
        ui.add_space(10.0);
    }
    ui.add(egui::Label::new(RichText::new(*device).size(SMALL).color(MUTED)).truncate());
    ui.add_space(10.0);

    // What the host reports it is encoding, when it is not the plain choice:
    // that is the one thing a tier's name cannot say for itself.
    let quality_note = match (model.tier, effective) {
        (Tier::Auto, Some(effective)) => format!("被控端在做「{}」", effective.label()),
        _ => String::new(),
    };
    controls::section(ui, "画质", &quality_note, |ui| {
        let options: Vec<_> = Tier::ALL
            .into_iter()
            .map(|tier| (tier, tier.label()))
            .collect();
        if let Some(tier) = grid(ui, &options, model.tier) {
            model.tier = tier;
            // A custom tier needs a bitrate; leaving it drops the old one, or
            // the host keeps a ceiling the user did not ask for.
            model.mbps = if tier == Tier::Custom {
                model.mbps.max(20).min(max_mbps)
            } else {
                0
            };
        }
    });

    if model.tier == Tier::Custom {
        let title = format!("码率上限 · {} Mbps", model.mbps);
        let bitrate_note = format!("最高 {max_mbps} Mbps");
        controls::section(ui, &title, &bitrate_note, |ui| {
            rate_editor(ui, &mut model.mbps, 1..=max_mbps, " Mbps");
            rate_presets(ui, &mut model.mbps, &bitrate_shortlist(), max_mbps);
        });
    }

    let fps_title = if model.fps == 0 {
        "帧率 · 自动".to_owned()
    } else {
        format!("帧率 · {} FPS", model.fps)
    };
    let fps_note = effective_fps
        .map(|fps| format!("被控端在发 {fps} FPS"))
        .unwrap_or_default();
    controls::section(ui, &fps_title, &fps_note, |ui| {
        rate_editor(ui, &mut model.fps, 0..=FOLLOW_SCREEN_FPS, " FPS");
        rate_presets(ui, &mut model.fps, &FRAME_RATES, FOLLOW_SCREEN_FPS);
    });

    controls::section(ui, "弱网时优先保证", "", |ui| {
        let options = [
            (Weak::FrameRate, Weak::FrameRate.label()),
            (Weak::Bitrate, Weak::Bitrate.label()),
        ];
        if let Some(weak) = grid(ui, &options, model.weak) {
            model.weak = weak;
        }
    });

    controls::section(ui, "游标", "", |ui| {
        let options = [(true, "画出远端游标"), (false, "不画")];
        if let Some(value) = grid(ui, &options, model.cursor) {
            model.cursor = value;
        }
    });

    controls::section(ui, "链接", "", |ui| {
        ui.add(egui::Label::new(RichText::new(link).size(SMALL).monospace().color(TEXT)).wrap());
        if controls::secondary_row(ui, "复制链接").clicked() {
            action.copy_link = true;
        }
        if !copy_note.is_empty() {
            ui.add(
                egui::Label::new(RichText::new(copy_note.as_str()).size(SMALL).color(MUTED)).wrap(),
            );
        }
    });

    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::MAX_CUSTOM_MBPS;

    /// The shortlist is inside the range the page states as its ceiling.
    #[test]
    fn the_bitrate_shortlist_matches_the_desktop_ceiling() {
        let choices = bitrate_shortlist();
        assert!(choices.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(choices.iter().all(|value| *value <= MAX_CUSTOM_MBPS));
        assert!(choices.contains(&20));
    }

    /// The page starts where a phone wants to be: automatic, 60 fps, frames
    /// shed before pixels.
    #[test]
    fn the_page_starts_at_the_phone_defaults() {
        let model = Model::default();
        assert_eq!(model.tier, Tier::Auto);
        assert_eq!(model.fps, 60);
        assert_eq!(model.weak, Weak::FrameRate);
        assert!(model.cursor);
    }

    /// The frame rates the page offers are the levels the protocol takes, and
    /// "自动" is 0, not a made-up number.
    #[test]
    fn the_frame_rates_include_following_the_screen() {
        assert_eq!(FRAME_RATES[0], 0);
        assert!(FRAME_RATES.contains(&60));
        assert!(FRAME_RATES.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(FRAME_RATES.iter().all(|fps| *fps <= FOLLOW_SCREEN_FPS));
    }
}

#[cfg(test)]
mod page_tests {
    use super::*;
    use egui::{Event, Modifiers, Pos2, Shape};

    #[derive(Default)]
    struct Page {
        height: f32,
        scroll: f32,
        labels: Vec<(String, Pos2)>,
        selected: Vec<egui::Rect>,
    }

    impl Page {
        fn record(&mut self, shape: &Shape) {
            match shape {
                Shape::Vec(shapes) => shapes.iter().for_each(|s| self.record(s)),
                Shape::Text(text) => self.labels.push((
                    text.galley.job.text.clone(),
                    text.pos + text.galley.rect.center().to_vec2(),
                )),
                Shape::Rect(rect) if rect.fill == theme::ACCENT => self.selected.push(rect.rect),
                _ => {}
            }
        }

        // Presets follow their editor. The FPS 自动 also follows the quality 自动.
        fn center(&self, label: &str) -> Pos2 {
            self.labels
                .iter()
                .rev()
                .find(|(text, _)| text == label)
                .unwrap_or_else(|| panic!("missing {label} in {:?}", self.labels))
                .1
        }

        fn picked(&self, label: &str) -> bool {
            let center = self.center(label);
            self.selected.iter().any(|rect| rect.contains(center))
        }
    }

    fn render(
        ctx: &egui::Context,
        model: &mut Model,
        view: &Context<'_>,
        events: Vec<Event>,
    ) -> Page {
        let mut input = egui::RawInput {
            focused: !events
                .iter()
                .any(|e| matches!(e, Event::WindowFocused(false))),
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(411.0, 891.0),
            )),
            ..Default::default()
        };
        let mut page = Page::default();
        // Paint the settled state after the input has been processed once.
        for pass in 0..2 {
            let mut frame = ctx.run_ui(input.clone(), |ui| {
                egui::CentralPanel::default()
                    .frame(controls::page_frame(ui.available_width()))
                    .show(ui, |ui| {
                        let area = controls::page_scroll("viewing-settings").show(ui, |ui| {
                            let before = ui.cursor().top();
                            body(ui, model, view);
                            page.height = ui.cursor().top() - before;
                        });
                        page.scroll = area.state.offset.y;
                    });
            });
            input.events.clear();
            // A test uploads no textures, and epaint panics on a dropped delta.
            frame.textures_delta.clear();
            if pass == 1 {
                for clipped in &frame.shapes {
                    page.record(&clipped.shape);
                }
            }
        }
        page
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn tap(pos: Pos2) -> Vec<Event> {
        vec![
            Event::PointerMoved(pos),
            button(pos, true),
            button(pos, false),
        ]
    }

    #[test]
    fn custom_rates_show_the_saved_values_and_only_exact_presets_light_up() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let view = Context {
            max_mbps: crate::prefs::MAX_CUSTOM_MBPS,
            effective_fps: Some(60),
            ..Context::default()
        };
        let mut model = Model {
            tier: Tier::Custom,
            mbps: 35,
            fps: 75,
            ..Model::default()
        };
        let saved = model;
        let page = render(&ctx, &mut model, &view, vec![]);
        assert_eq!(model, saved);
        page.center("码率上限 · 35 Mbps");
        page.center("帧率 · 75 FPS");
        page.center("被控端在发 60 FPS");
        for label in [
            "5", "10", "20", "50", "100", "200", "自动", "30", "60", "90", "144",
        ] {
            assert!(!page.picked(label), "unexpected highlight on {label}");
        }

        let page = render(&ctx, &mut model, &view, tap(page.center("20")));
        assert_eq!((model.mbps, model.fps), (20, 75));
        assert!(page.picked("20"));
        let page = render(&ctx, &mut model, &view, tap(page.center("60")));
        assert_eq!(model.fps, 60);
        assert!(page.picked("60"));
        let page = render(&ctx, &mut model, &view, tap(page.center("自动")));
        assert_eq!(model.fps, 0);
        assert!(page.picked("自动"));
        assert!(!page.picked("60"));
        page.center("帧率 · 自动");

        let page = render(&ctx, &mut model, &view, tap(page.center("+")));
        assert_eq!(model.fps, 1);
        let page = render(&ctx, &mut model, &view, tap(page.center("−")));
        assert_eq!(model.fps, 0);
        assert!(page.picked("自动"));
    }

    #[test]
    fn swiping_over_a_rate_scrolls_without_editing() {
        use egui::TouchPhase;
        let touch = |pos, phase| Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(1),
            phase,
            pos,
            force: None,
        };
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let view = Context {
            max_mbps: 42,
            ..Context::default()
        };
        let mut model = Model {
            tier: Tier::Custom,
            mbps: 35,
            fps: FOLLOW_SCREEN_FPS + 1,
            ..Model::default()
        };
        let saved = model;
        // Let egui detect the touchscreen before it registers the scroll area.
        let page = render(
            &ctx,
            &mut model,
            &view,
            vec![
                touch(Pos2::ZERO, TouchPhase::Start),
                touch(Pos2::ZERO, TouchPhase::End),
            ],
        );
        let start = page.center("35 Mbps");
        let end = start - egui::vec2(0.0, 80.0);
        render(
            &ctx,
            &mut model,
            &view,
            vec![
                touch(start, TouchPhase::Start),
                Event::PointerMoved(start),
                button(start, true),
            ],
        );
        render(
            &ctx,
            &mut model,
            &view,
            vec![touch(end, TouchPhase::Move), Event::PointerMoved(end)],
        );
        let page = render(
            &ctx,
            &mut model,
            &view,
            vec![
                touch(end, TouchPhase::End),
                button(end, false),
                Event::PointerGone,
            ],
        );
        assert!(page.scroll > 0.0);
        assert_eq!(model, saved);
        assert!(ctx.memory(|m| m.focused().is_none()));
    }

    #[test]
    fn number_entry_commits_once_and_obeys_each_limit() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let view = Context {
            max_mbps: 42,
            ..Context::default()
        };
        let mut model = Model {
            tier: Tier::Custom,
            mbps: 35,
            fps: 75,
            ..Model::default()
        };
        let mut page = render(&ctx, &mut model, &view, vec![]);
        for (label, typed, expected) in [
            ("35 Mbps", "0", (1, 75)),
            ("1 Mbps", "999", (42, 75)),
            ("75 FPS", "999", (42, FOLLOW_SCREEN_FPS)),
            ("240 FPS", "0", (42, 0)),
            ("跟随屏幕", "75", (42, 75)),
            ("42 Mbps", "35", (35, 75)),
        ] {
            let saved = model;
            render(&ctx, &mut model, &view, tap(page.center(label)));
            render(&ctx, &mut model, &view, vec![Event::Text(typed.to_owned())]);
            assert_eq!(model, saved, "a draft was sent before confirmation");
            let enter = |pressed| Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            };
            page = render(&ctx, &mut model, &view, vec![enter(true), enter(false)]);
            assert_eq!(
                (model.mbps, model.fps),
                expected,
                "entered {typed} over {label}"
            );
        }

        render(&ctx, &mut model, &view, tap(page.center("75 FPS")));
        render(&ctx, &mut model, &view, vec![Event::Text("72".into())]);
        assert_eq!(model.fps, 75);
        ctx.memory_mut(|m| m.surrender_focus(m.focused().expect("focused rate")));
        render(&ctx, &mut model, &view, vec![]);
        assert_eq!(model.fps, 72);
    }

    /// The page stays the height of its choices.
    ///
    /// Every card used to carry a paragraph under it explaining what the
    /// choices above it meant, and six of them made the page half again as tall
    /// as the controls it holds: on a phone the reader scrolled through prose to
    /// reach the next setting. This is the budget that keeps it that way — the
    /// six sections, their cards and the page's own margins.
    #[test]
    fn the_page_is_no_taller_than_its_choices() {
        // The tallest arrangement: a custom bitrate adds the one section the
        // other tiers leave out.
        let mut model = Model {
            tier: Tier::Custom,
            ..Model::default()
        };
        let view = Context {
            device: "Workstation",
            effective: Some(Tier::High),
            effective_fps: Some(60),
            max_mbps: 500,
            ..Context::default()
        };
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let height = render(&ctx, &mut model, &view, vec![]).height;
        // The same page, with a paragraph under each card, came to 1419 pt in
        // the preview: the sentences cost more than the controls they explain.
        // The readouts beside the headings bring it under 1150; this keeps it
        // there.
        assert!(
            height <= 1150.0,
            "the settings page came out {height} pt tall at phone width: \
             a sentence under a card costs more room than the card's own controls"
        );
    }

    /// A section with no readout is a heading and its card, nothing more: the
    /// heading row must not inherit the height of a control a finger hits.
    #[test]
    fn a_section_is_a_heading_and_its_choices() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(411.0, 891.0),
            )),
            ..Default::default()
        };
        let mut height = f32::NAN;
        for _ in 0..2 {
            let mut frame = ctx.run_ui(input.clone(), |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        let before = ui.cursor().top();
                        controls::section_header(ui, "游标", "");
                        height = ui.cursor().top() - before;
                    });
            });
            frame.textures_delta.clear();
        }
        // A line of 13 pt text and the gaps around it. A heading that
        // inherited the theme's interact size would be 46 pt on its own, and
        // six of those put the page a screen further down.
        assert!(
            height < theme::CONTROL_HEIGHT,
            "the heading row came out {height} pt tall: it grew to a control's height"
        );
    }
    #[test]
    fn a_window_focus_change_preserves_the_numeric_draft() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let view = Context {
            max_mbps: 500,
            ..Default::default()
        };
        let mut model = Model {
            fps: 75,
            ..Default::default()
        };
        let page = render(&ctx, &mut model, &view, vec![]);
        render(&ctx, &mut model, &view, tap(page.center("75 FPS")));
        render(&ctx, &mut model, &view, vec![Event::Text("72".into())]);
        render(&ctx, &mut model, &view, vec![Event::WindowFocused(false)]);
        render(&ctx, &mut model, &view, vec![Event::WindowFocused(true)]);
        assert_eq!(model.fps, 75);
        ctx.memory_mut(|memory| memory.surrender_focus(memory.focused().unwrap()));
        render(&ctx, &mut model, &view, vec![]);
        assert_eq!(model.fps, 72);
    }
}
