//! Pure Android touch cancellation, mirror bookkeeping and overlay input gates.
//!
//! `android_input` only compiles on Android, so the decisions that must hold for
//! `ACTION_CANCEL`, `FLAG_CANCELED` (`0x20`), egui's mirrored primary pointer and
//! blocking overlays live here where host tests exercise them directly.

use egui::{Pos2, pos2, vec2};
use winit::{
    dpi::PhysicalPosition,
    event::{DeviceId, ElementState, MouseButton, Touch, TouchPhase, WindowEvent},
};

/// NDK `AMOTION_EVENT_FLAG_CANCELED` (API 33+): this pointer's `ACTION_POINTER_UP`
/// is an accidental-touch rejection, not a real finger lift.
pub const FLAG_CANCELED: u32 = 0x20;

/// How far (in egui points) a synthetic cancel-release moves away from the touch
/// position. Must exceed egui's default `max_click_dist` (6 points) so the release
/// can never be counted as a click on whatever widget sits under the finger.
pub const CANCEL_RELEASE_DISPLACEMENT: f32 = 64.0;

pub fn cancel_release_pos(pos: Pos2) -> Pos2 {
    pos + vec2(CANCEL_RELEASE_DISPLACEMENT, CANCEL_RELEASE_DISPLACEMENT)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RawTouchAction {
    Down,
    PointerDown,
    Up,
    PointerUp,
    Cancel,
    Move,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchPoint {
    pub id: u64,
    pub x: f64,
    pub y: f64,
    pub palm: bool,
}

/// Planned `(pointer_index_in_event, phase)` pairs in the order they must be
/// delivered. A whole-event `ACTION_CANCEL` cancels every pointer; `FLAG_CANCELED`
/// on a single `POINTER_UP` cancels only that pointer and leaves the others down.
pub fn plan_touch(
    action: RawTouchAction,
    flags: u32,
    pointer_index: usize,
    pointer_count: usize,
) -> Vec<(usize, TouchPhase)> {
    if action == RawTouchAction::Cancel {
        return (0..pointer_count)
            .map(|index| (index, TouchPhase::Cancelled))
            .collect();
    }
    if flags & FLAG_CANCELED != 0 {
        return if pointer_index < pointer_count {
            vec![(pointer_index, TouchPhase::Cancelled)]
        } else {
            Vec::new()
        };
    }
    match action {
        RawTouchAction::Down | RawTouchAction::PointerDown if pointer_index < pointer_count => {
            vec![(pointer_index, TouchPhase::Started)]
        }
        RawTouchAction::Up | RawTouchAction::PointerUp if pointer_index < pointer_count => {
            vec![(pointer_index, TouchPhase::Ended)]
        }
        RawTouchAction::Move => (0..pointer_count)
            .map(|index| (index, TouchPhase::Moved))
            .collect(),
        _ => Vec::new(),
    }
}

/// Converts raw Android touch motion into winit `WindowEvent`s for egui-winit.
///
/// egui-winit's `on_touch` turns `Cancelled` for the mirrored finger into
/// `Touch(Cancel)` + `PointerGone` only, never `PointerButton(false)`, which leaves
/// egui's `InputState::pointer.down` set forever. For that mirrored finger we
/// immediately append a displaced `CursorMoved`, a `MouseInput(Released)` and a
/// `CursorLeft`: egui-winit then emits `PointerMoved`, `PointerButton(false)` (not
/// a click because of the displacement) and `PointerGone`, clearing `down` while
/// `viewer::drive` skips the whole mirror sequence locally.
#[derive(Default, Debug)]
pub struct TouchRouter {
    primary_touch: Option<u64>,
    palm_ids: Vec<u64>,
}

impl TouchRouter {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn motion(
        &mut self,
        action: RawTouchAction,
        flags: u32,
        pointer_index: usize,
        pointers: &[TouchPoint],
        device_id: DeviceId,
        pixels_per_point: f32,
        emit: &mut impl FnMut(WindowEvent),
    ) {
        self.motion_except(
            action,
            flags,
            pointer_index,
            pointers,
            &[],
            device_id,
            pixels_per_point,
            emit,
        );
    }

    pub fn motion_except(
        &mut self,
        action: RawTouchAction,
        flags: u32,
        pointer_index: usize,
        pointers: &[TouchPoint],
        skip_ids: &[u64],
        device_id: DeviceId,
        pixels_per_point: f32,
        emit: &mut impl FnMut(WindowEvent),
    ) {
        self.palm_ids
            .retain(|id| pointers.iter().any(|point| point.id == *id));
        let ppp = if pixels_per_point.is_finite() && pixels_per_point > 0.0 {
            pixels_per_point as f64
        } else {
            1.0
        };
        for (index, phase) in plan_touch(action, flags, pointer_index, pointers.len()) {
            let point = &pointers[index];
            if point.palm || self.palm_ids.contains(&point.id) || skip_ids.contains(&point.id) {
                match phase {
                    TouchPhase::Started => self.palm_ids.push(point.id),
                    TouchPhase::Ended | TouchPhase::Cancelled => {
                        self.palm_ids.retain(|id| *id != point.id);
                    }
                    TouchPhase::Moved => {}
                }
                // A palm contact was never shown to egui or the gesture machine.
                continue;
            }
            emit(WindowEvent::Touch(Touch {
                device_id,
                phase,
                id: point.id,
                location: PhysicalPosition::new(point.x, point.y),
                force: None,
            }));
            match phase {
                TouchPhase::Started => {
                    if self.primary_touch.is_none() {
                        self.primary_touch = Some(point.id);
                    }
                }
                TouchPhase::Ended => {
                    if self.primary_touch == Some(point.id) {
                        self.primary_touch = None;
                    }
                }
                TouchPhase::Cancelled => {
                    if self.primary_touch == Some(point.id) {
                        self.primary_touch = None;
                        let at = cancel_release_pos(pos2(
                            (point.x / ppp) as f32,
                            (point.y / ppp) as f32,
                        ));
                        emit(WindowEvent::CursorMoved {
                            device_id,
                            position: PhysicalPosition::new(at.x as f64 * ppp, at.y as f64 * ppp),
                        });
                        emit(WindowEvent::MouseInput {
                            device_id,
                            state: ElementState::Released,
                            button: MouseButton::Left,
                        });
                        emit(WindowEvent::CursorLeft { device_id });
                    }
                }
                TouchPhase::Moved => {}
            }
        }
    }
}

/// Viewer overlays that pause remote input while leaving local overlay controls
/// and release traffic working.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OverlayInputs {
    pub clipboard_overlay: bool,
    pub drawing_overlay: bool,
    pub sheet_open: bool,
}

impl OverlayInputs {
    /// Blocks touch driving, canvas mouse, hardware keyboard and soft keyboard on
    /// the channel itself (`ControlChannel::input_blocked`).
    pub fn blocks_remote_input(self) -> bool {
        self.clipboard_overlay || self.drawing_overlay
    }

    /// Also closes the Android external-keyboard route while a tool sheet is open;
    /// key chips tapped inside that sheet are local egui buttons and still work.
    pub fn blocks_external_keyboard(self) -> bool {
        self.blocks_remote_input() || self.sheet_open
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyDisposition {
    Back,
    Forward {
        usage: u32,
        down: bool,
        repeat: bool,
    },
    Swallow,
    Unhandled,
}

/// Android `KeyCharacterMap.VIRTUAL_KEYBOARD` device id (-1).
#[allow(dead_code)]
pub const VIRTUAL_KEYBOARD_DEVICE_ID: i32 = -1;

/// Mirrors the Java guard in `RemoteEditor` `Wrapper.sendKeyEvent`: `pkey` may only
/// be produced by an IME explicit `InputConnection.sendKeyEvent` delegate arriving
/// from the virtual keyboard device (`-1`). Hardware physical keys (`device_id != -1`)
/// are handled exclusively by `android_input` via [`key_disposition`] (which returns
/// `Handled` to the native queue), so hardware keys never double-send through Java.
#[allow(dead_code)]
pub fn java_ime_delegate_key_allowed(device_id: i32) -> bool {
    device_id == VIRTUAL_KEYBOARD_DEVICE_ID
}

/// Pure key routing for `android_input`: Back/Escape navigation, remote hardware
/// keys and overlay gates. Key releases always pierce the block gate; non-release
/// keys are swallowed while blocked so they never reach egui widgets either.
/// Single physical route while remote keyboard is open (`driving == true`): every
/// hardware key maps to `Forward`, `Swallow` or `Back` — all answered with
/// `InputStatus::Handled` by `android_input` — except Escape while `blocked`, which
/// intentionally goes `Unhandled` so egui closes the local overlay.
pub fn key_disposition(
    is_back: bool,
    is_escape: bool,
    is_mouse_source: bool,
    action_is_down: bool,
    action_is_up: bool,
    repeat_count: i32,
    driving: bool,
    blocked: bool,
    usage: Option<u32>,
) -> KeyDisposition {
    if !action_is_down && !action_is_up {
        return KeyDisposition::Unhandled;
    }
    if is_back && is_mouse_source {
        // Android synthesizes KEYCODE_BACK for a mouse side button.
        return KeyDisposition::Swallow;
    }
    if is_escape && driving && blocked {
        // Hand Escape to egui so local handle_back closes the blocking overlay.
        return KeyDisposition::Unhandled;
    }
    if is_back || (is_escape && !driving) {
        return if action_is_down && repeat_count == 0 {
            KeyDisposition::Back
        } else {
            KeyDisposition::Swallow
        };
    }
    if driving {
        return match usage {
            Some(usage) if !action_is_down => KeyDisposition::Forward {
                usage,
                down: false,
                repeat: false,
            },
            Some(usage) if !blocked => KeyDisposition::Forward {
                usage,
                down: true,
                repeat: repeat_count > 0,
            },
            _ => KeyDisposition::Swallow,
        };
    }
    KeyDisposition::Unhandled
}

/// Faithful model of egui-winit 0.36's `window_event` translation for the winit
/// window events our input layer emits (`simulate_touch_screen = false`).
#[cfg(test)]
pub(crate) mod test_mirror {
    use super::*;
    use egui::{Event, PointerButton};

    pub(crate) struct EguiWinitWindowMirror {
        pointer_touch_id: Option<u64>,
        pointer_pos: Option<Pos2>,
        pub pixels_per_point: f32,
    }

    impl Default for EguiWinitWindowMirror {
        fn default() -> Self {
            Self {
                pointer_touch_id: None,
                pointer_pos: None,
                pixels_per_point: 1.0,
            }
        }
    }

    fn button(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    impl EguiWinitWindowMirror {
        pub(crate) fn with_scale(pixels_per_point: f32) -> Self {
            Self {
                pixels_per_point,
                ..Default::default()
            }
        }

        fn to_points(&self, position: PhysicalPosition<f64>) -> Pos2 {
            pos2(
                (position.x as f32) / self.pixels_per_point,
                (position.y as f32) / self.pixels_per_point,
            )
        }

        fn mouse_button(&mut self, out: &mut Vec<Event>, state: ElementState, button: MouseButton) {
            if let Some(pos) = self.pointer_pos {
                let button = match button {
                    MouseButton::Left => PointerButton::Primary,
                    MouseButton::Right => PointerButton::Secondary,
                    MouseButton::Middle => PointerButton::Middle,
                    MouseButton::Back => PointerButton::Extra1,
                    MouseButton::Forward => PointerButton::Extra2,
                    _ => return,
                };
                out.push(self::button(pos, button, state == ElementState::Pressed));
            }
        }

        pub(crate) fn window_event(&mut self, event: &WindowEvent) -> Vec<Event> {
            let mut out = Vec::new();
            match *event {
                WindowEvent::Touch(touch) => {
                    let pos = self.to_points(touch.location);
                    out.push(Event::Touch {
                        device_id: egui::TouchDeviceId(0),
                        id: egui::TouchId(touch.id),
                        phase: match touch.phase {
                            TouchPhase::Started => egui::TouchPhase::Start,
                            TouchPhase::Moved => egui::TouchPhase::Move,
                            TouchPhase::Ended => egui::TouchPhase::End,
                            TouchPhase::Cancelled => egui::TouchPhase::Cancel,
                        },
                        pos,
                        force: None,
                    });
                    if self.pointer_touch_id.is_none() || self.pointer_touch_id == Some(touch.id) {
                        match touch.phase {
                            TouchPhase::Started => {
                                self.pointer_touch_id = Some(touch.id);
                                self.pointer_pos = Some(pos);
                                out.push(Event::PointerMoved(pos));
                                out.push(button(pos, PointerButton::Primary, true));
                            }
                            TouchPhase::Moved => {
                                self.pointer_pos = Some(pos);
                                out.push(Event::PointerMoved(pos));
                            }
                            TouchPhase::Ended => {
                                self.pointer_touch_id = None;
                                self.mouse_button(
                                    &mut out,
                                    ElementState::Released,
                                    MouseButton::Left,
                                );
                                self.pointer_pos = None;
                                out.push(Event::PointerGone);
                            }
                            TouchPhase::Cancelled => {
                                self.pointer_touch_id = None;
                                self.pointer_pos = None;
                                out.push(Event::PointerGone);
                            }
                        }
                    }
                }
                WindowEvent::CursorMoved { position, .. } => {
                    let pos = self.to_points(position);
                    self.pointer_pos = Some(pos);
                    out.push(Event::PointerMoved(pos));
                }
                WindowEvent::MouseInput { state, button, .. } => {
                    self.mouse_button(&mut out, state, button);
                }
                WindowEvent::CursorLeft { .. } => {
                    self.pointer_pos = None;
                    out.push(Event::PointerGone);
                }
                _ => {}
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(list: &[(u64, f64, f64)]) -> Vec<TouchPoint> {
        list.iter()
            .map(|&(id, x, y)| TouchPoint {
                id,
                x,
                y,
                palm: false,
            })
            .collect()
    }

    fn touch_summary(events: &[WindowEvent]) -> Vec<(u64, TouchPhase)> {
        events
            .iter()
            .filter_map(|e| match e {
                WindowEvent::Touch(t) => Some((t.id, t.phase)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn flag_canceled_pointer_up_cancels_only_target_pointer() {
        let planned = plan_touch(RawTouchAction::PointerUp, FLAG_CANCELED, 1, 3);
        assert_eq!(planned, vec![(1, TouchPhase::Cancelled)]);
        // Non-zero other bits without FLAG_CANCELED do not cancel.
        assert_eq!(
            plan_touch(RawTouchAction::PointerUp, 0x10, 1, 3),
            vec![(1, TouchPhase::Ended)]
        );
    }

    #[test]
    fn action_cancel_cancels_every_pointer_and_releases_mirror_once() {
        let pointers = points(&[(10, 100.0, 200.0), (11, 300.0, 400.0)]);
        let mut router = TouchRouter::default();
        let mut events = Vec::new();
        router.motion(
            RawTouchAction::Down,
            0,
            0,
            &pointers[..1],
            DeviceId::dummy(),
            1.0,
            &mut |e| events.push(e),
        );
        events.clear();
        router.motion(
            RawTouchAction::PointerDown,
            0,
            1,
            &pointers,
            DeviceId::dummy(),
            1.0,
            &mut |e| events.push(e),
        );
        assert_eq!(touch_summary(&events), vec![(11, TouchPhase::Started)]);
        events.clear();
        router.motion(
            RawTouchAction::Cancel,
            0,
            0,
            &pointers,
            DeviceId::dummy(),
            1.0,
            &mut |e| events.push(e),
        );
        assert_eq!(
            touch_summary(&events),
            vec![(10, TouchPhase::Cancelled), (11, TouchPhase::Cancelled)]
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, WindowEvent::MouseInput { .. }))
                .count(),
            1,
            "only the mirrored primary finger needs synthetic MouseInput release"
        );
        let mut mirror = test_mirror::EguiWinitWindowMirror::default();
        let emitted: Vec<_> = events.iter().flat_map(|e| mirror.window_event(e)).collect();
        assert!(
            emitted
                .iter()
                .any(|e| matches!(e, egui::Event::PointerButton { pressed: false, .. }))
        );
    }

    #[test]
    fn palm_contacts_are_never_forwarded() {
        let mut router = TouchRouter::default();
        let mut events = Vec::new();
        let palm = [TouchPoint {
            id: 5,
            x: 10.0,
            y: 10.0,
            palm: true,
        }];
        router.motion(
            RawTouchAction::Down,
            0,
            0,
            &palm,
            DeviceId::dummy(),
            2.0,
            &mut |e| events.push(e),
        );
        assert!(events.is_empty());
        router.motion(
            RawTouchAction::Up,
            0,
            0,
            &palm,
            DeviceId::dummy(),
            2.0,
            &mut |e| events.push(e),
        );
        assert!(events.is_empty());
    }

    #[test]
    fn overlay_gate_matrix_separates_hard_overlay_and_sheet() {
        let base = OverlayInputs::default();
        assert!(!base.blocks_remote_input());
        assert!(!base.blocks_external_keyboard());

        let sheet = OverlayInputs {
            sheet_open: true,
            ..base
        };
        assert!(!sheet.blocks_remote_input());
        assert!(sheet.blocks_external_keyboard());

        for hard in [
            OverlayInputs {
                clipboard_overlay: true,
                ..base
            },
            OverlayInputs {
                drawing_overlay: true,
                ..base
            },
        ] {
            assert!(hard.blocks_remote_input());
            assert!(hard.blocks_external_keyboard());
        }
    }

    #[test]
    fn key_disposition_releases_pierce_and_blocked_presses_never_leak() {
        use crate::input_router::KeyDisposition as D;
        let usage = Some(0x04);
        assert_eq!(
            key_disposition(false, false, false, true, false, 0, true, true, usage),
            D::Swallow
        );
        assert_eq!(
            key_disposition(false, false, false, false, true, 0, true, true, usage),
            D::Forward {
                usage: 0x04,
                down: false,
                repeat: false
            }
        );
        assert_eq!(
            key_disposition(true, false, false, true, false, 0, true, true, None),
            D::Back
        );
        assert_eq!(
            key_disposition(true, false, false, false, true, 0, true, true, None),
            D::Swallow
        );
        assert_eq!(
            key_disposition(true, false, true, true, false, 0, false, false, None),
            D::Swallow,
            "mouse side-button Back is swallowed"
        );
        assert_eq!(
            key_disposition(false, true, false, true, false, 0, true, true, usage),
            D::Unhandled,
            "Escape on a blocked viewer reaches local egui handle_back"
        );
        assert_eq!(
            key_disposition(false, false, false, true, false, 0, true, false, usage),
            D::Forward {
                usage: 0x04,
                down: true,
                repeat: false
            }
        );
        assert_eq!(
            key_disposition(false, false, false, true, false, 2, true, false, usage),
            D::Forward {
                usage: 0x04,
                down: true,
                repeat: true
            }
        );
        assert_eq!(
            key_disposition(false, false, false, true, false, 1, true, false, usage),
            D::Forward {
                usage: 0x04,
                down: true,
                repeat: true
            }
        );
    }

    use crate::control::State as ChannelState;
    use crate::control::test_support::Session;
    use crate::ui::gesture::{Action, Gesture, LEFT};
    use crate::ui::layout::{self, Layout};
    use crate::ui::theme;
    use crate::ui::viewer::{self, Control, ControlState, Picture, ViewerAction, ViewerState};

    struct CanvasWorld {
        ctx: egui::Context,
        texture: egui::TextureHandle,
        screen: egui::Rect,
        state: ViewerState,
        gesture: Gesture,
        session: Session,
        router: TouchRouter,
        mirror: test_mirror::EguiWinitWindowMirror,
        active: Vec<TouchPoint>,
        clipboard_overlay: bool,
        drawing_overlay: bool,
        gate: crate::control::InputGateState,
        pointers_ppp: f32,
    }

    impl CanvasWorld {
        fn new(pp_pixels_per_point: f32) -> Self {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            ctx.set_pixels_per_point(pp_pixels_per_point);
            let texture = ctx.load_texture(
                "w02-desktop",
                egui::ColorImage::filled([16, 9], egui::Color32::GRAY),
                Default::default(),
            );
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 360.0));
            Self {
                ctx,
                texture,
                screen,
                state: ViewerState::default(),
                gesture: Gesture::default(),
                session: Session::new(),
                router: TouchRouter::default(),
                mirror: test_mirror::EguiWinitWindowMirror::with_scale(pp_pixels_per_point),
                active: Vec::new(),
                clipboard_overlay: false,
                drawing_overlay: false,
                gate: crate::control::InputGateState {
                    overlay_blocked: false,
                    control_holding: true,
                },
                pointers_ppp: pp_pixels_per_point,
            }
        }

        fn hud(&self) -> Layout {
            Layout::new(layout::Input {
                area: self.screen,
                size: egui::vec2(1920.0, 1080.0),
                chrome: true,
                tools: 4,
                sheet: None,
                sheet_height: 0.0,
            })
        }

        fn free_pos(&self) -> Pos2 {
            self.hud().target.center()
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let gates = OverlayInputs {
                clipboard_overlay: self.clipboard_overlay,
                drawing_overlay: self.drawing_overlay,
                sheet_open: self.state.sheet_open(),
            };
            let hard_overlay = gates.blocks_remote_input();
            self.session.channel.set_input_blocked(hard_overlay);
            let holding = self.session.channel.state() == ChannelState::Holding;
            if self.gate.update(crate::control::InputGateState {
                overlay_blocked: gates.blocks_external_keyboard(),
                control_holding: holding,
            }) {
                let mut local = self.gesture.release();
                self.state.release_mouse(&mut local);
                self.session.channel.release_remote_inputs(&local);
            }
            let input = egui::RawInput {
                screen_rect: Some(self.screen),
                focused: true,
                events,
                ..Default::default()
            };
            let mut action = ViewerAction::default();
            let mut tapped = false;
            let control = Control {
                state: if holding {
                    ControlState::Holding
                } else {
                    ControlState::Viewing
                },
                granted: true,
                held_by: None,
                mode: self.gesture.mode(),
            };
            let channel = self.session.channel.clone();
            let state = &mut self.state;
            let mut gesture = if hard_overlay {
                None
            } else {
                Some(&mut self.gesture)
            };
            let mut out = self.ctx.run_ui(input, |ui| {
                viewer::picture(
                    ui,
                    state,
                    Picture {
                        texture: Some(&self.texture),
                        size: egui::vec2(1920.0, 1080.0),
                        connecting: false,
                        status: "",
                        stats: "",
                        summary: "",
                        limit: "",
                        held: crate::ui::transport::Tier::High,
                        typing: crate::ui::panels::Typing::Direct,
                        error: "",
                        chrome: true,
                        alias: "w02".to_owned(),
                        control: control.clone(),
                        zoom: 1.0,
                        smart_gestures: false,
                        two_finger_right: true,
                        haptics: false,
                        trackpad_sensitivity: 1.0,
                        trackpad_natural_scroll: false,
                        trackpad_accel: 1,
                        latched: &[],
                    },
                    &mut action,
                    &mut tapped,
                    gesture.as_deref_mut(),
                    None,
                    &[],
                    &mut |actions: &[Action]| channel.send_actions(actions),
                );
            });
            out.textures_delta.clear();
            self.session.flush();
        }

        fn touch_motion(&mut self, action: RawTouchAction, flags: u32, pointer_index: usize) {
            let mut window_events = Vec::new();
            self.router.motion(
                action,
                flags,
                pointer_index,
                &self.active,
                winit::event::DeviceId::dummy(),
                self.pointers_ppp,
                &mut |e| window_events.push(e),
            );
            let mut events = Vec::new();
            for event in &window_events {
                events.extend(self.mirror.window_event(event));
            }
            // Android removes lifted/cancelled pointers only from subsequent events.
            match action {
                RawTouchAction::Up | RawTouchAction::PointerUp => {
                    if pointer_index < self.active.len() {
                        self.active.remove(pointer_index);
                    }
                }
                RawTouchAction::Cancel => self.active.clear(),
                _ if flags & FLAG_CANCELED != 0 => {
                    if pointer_index < self.active.len() {
                        self.active.remove(pointer_index);
                    }
                }
                _ => {}
            }
            self.frame(events);
        }

        fn press_finger(&mut self, id: u64, pos: Pos2) {
            if self.active.is_empty() {
                self.active.push(TouchPoint {
                    id,
                    x: pos.x as f64 * self.pointers_ppp as f64,
                    y: pos.y as f64 * self.pointers_ppp as f64,
                    palm: false,
                });
                self.touch_motion(RawTouchAction::Down, 0, 0);
            } else {
                let index = self.active.len();
                self.active.push(TouchPoint {
                    id,
                    x: pos.x as f64 * self.pointers_ppp as f64,
                    y: pos.y as f64 * self.pointers_ppp as f64,
                    palm: false,
                });
                self.touch_motion(RawTouchAction::PointerDown, 0, index);
            }
        }

        fn lift_finger(&mut self, id: u64, flag_canceled: bool) {
            let index = self
                .active
                .iter()
                .position(|p| p.id == id)
                .expect("finger is down");
            let action = if self.active.len() == 1 {
                RawTouchAction::Up
            } else {
                RawTouchAction::PointerUp
            };
            self.touch_motion(action, if flag_canceled { FLAG_CANCELED } else { 0 }, index);
        }

        fn cancel_all(&mut self) {
            self.touch_motion(RawTouchAction::Cancel, 0, 0);
        }

        fn assert_pointer_released(&self) {
            assert!(
                !self.ctx.input(|i| i.pointer.any_down()),
                "egui pointer.any_down() must be false after cancel/up"
            );
            assert!(
                !self.ctx.input(|i| i.any_touches()),
                "egui TouchState must have no active touches after cancel/up"
            );
        }

        fn assert_remote_clean(&self) {
            assert_eq!(self.session.host.mask, 0, "remote_held mask must be 0");
            assert_eq!(self.session.channel.held_mouse_buttons_mask(), 0);
            assert!(self.gesture.local_contacts_empty());
        }

        fn clean_tap_sends_exact_pair(&mut self) {
            self.session.host.clear_edges();
            let p = self.free_pos();
            self.press_finger(777, p);
            self.lift_finger(777, false);
            self.frame(vec![]);
            assert_eq!(
                self.session.host.buttons,
                [(LEFT, true), (LEFT, false)],
                "clean tap after cancellation produces one DOWN/UP pair"
            );
            assert_eq!(self.session.host.mask, 0);
            self.assert_pointer_released();
        }
    }

    #[test]
    fn cancel_and_flag_canceled_sequences_leave_no_pointer_or_remote_stick() {
        for ppp in [1.0_f32, 2.75] {
            for drag_first in [false, true] {
                let mut world = CanvasWorld::new(ppp);
                let p = world.free_pos();
                world.press_finger(1, p);
                assert!(world.ctx.input(|i| i.pointer.any_down()));
                if drag_first {
                    world.touch_motion(RawTouchAction::Move, 0, 0);
                    // Drag far enough past slop so Trackpad/Direct presses remote LEFT.
                    world.active[0].x += 120.0 * ppp as f64;
                    world.touch_motion(RawTouchAction::Move, 0, 0);
                }
                world.session.host.clear_edges();
                world.cancel_all();
                world.assert_pointer_released();
                world.assert_remote_clean();
                assert!(
                    !world.session.host.buttons.iter().any(|&(_, down)| down),
                    "cancel never emits a new remote button press (ppp={ppp}, drag={drag_first})"
                );

                world.session.host.clear_edges();
                world.press_finger(2, p);
                world.lift_finger(2, true); // FLAG_CANCELED 0x20 on UP
                world.assert_pointer_released();
                world.assert_remote_clean();
                assert!(
                    !world.session.host.buttons.iter().any(|&(_, down)| down),
                    "FLAG_CANCELED tap produces no click DOWN"
                );
                world.clean_tap_sends_exact_pair();
            }
        }
    }

    #[test]
    fn cancel_over_hud_tool_never_clicks_and_clears_pointer() {
        let mut world = CanvasWorld::new(2.0);
        let tool_center = world.hud().tool(0, 4).center();
        world.press_finger(10, tool_center);
        assert!(world.ctx.input(|i| i.pointer.any_down()));
        world.cancel_all();
        world.assert_pointer_released();
        assert!(
            !world.state.sheet_open(),
            "cancel on HUD tool must not click it"
        );
        assert_eq!(world.session.host.mask, 0);

        // Clean tap on HUD tool still opens the sheet, and sheet blocks external keys.
        world.press_finger(11, tool_center);
        world.lift_finger(11, false);
        assert!(world.state.sheet_open(), "clean tap opens Operations sheet");
        assert!(
            OverlayInputs {
                sheet_open: world.state.sheet_open(),
                ..OverlayInputs::default()
            }
            .blocks_external_keyboard()
        );
        assert!(!world.session.host.buttons.iter().any(|&(_, down)| down));
    }

    #[test]
    fn flag_canceled_secondary_pointer_keeps_primary_and_other_finger_working() {
        let mut world = CanvasWorld::new(1.0);
        let p0 = world.free_pos();
        let p1 = p0 + egui::vec2(80.0, 30.0);
        world.press_finger(100, p0);
        world.press_finger(101, p1);
        assert!(world.ctx.input(|i| i.any_touches()));
        // Finger 101 is flagged cancelled by palm rejection; finger 100 stays down.
        world.lift_finger(101, true);
        assert_eq!(world.active.len(), 1);
        assert_eq!(world.active[0].id, 100);
        assert!(
            !world.gesture.local_contacts_empty(),
            "other finger stays active in gesture machine"
        );
        assert!(
            world.ctx.input(|i| i.any_touches()),
            "TouchState keeps primary finger active"
        );
        world.lift_finger(100, false);
        world.assert_pointer_released();
        world.assert_remote_clean();
        world.clean_tap_sends_exact_pair();
    }

    #[test]
    fn touch_cancel_does_not_release_physical_mouse_left_button() {
        let mut world = CanvasWorld::new(1.0);
        let p = world.free_pos();
        // Physical mouse left press through the same winit mirror egui-winit uses.
        let mut events = Vec::new();
        for we in [
            winit::event::WindowEvent::CursorMoved {
                device_id: winit::event::DeviceId::dummy(),
                position: winit::dpi::PhysicalPosition::new(p.x as f64, p.y as f64),
            },
            winit::event::WindowEvent::MouseInput {
                device_id: winit::event::DeviceId::dummy(),
                state: winit::event::ElementState::Pressed,
                button: winit::event::MouseButton::Left,
            },
        ] {
            events.extend(world.mirror.window_event(&we));
        }
        world.frame(events);
        assert_ne!(world.session.host.mask & LEFT, 0, "physical LEFT held");

        world.press_finger(55, p + egui::vec2(10.0, 5.0));
        world.cancel_all();
        assert_ne!(
            world.session.host.mask & LEFT,
            0,
            "cancelling a touch must not release a concurrently held physical mouse LEFT"
        );

        // Real android_input::motion emits CursorMoved before every mouse button event.
        let release_events = [
            winit::event::WindowEvent::CursorMoved {
                device_id: winit::event::DeviceId::dummy(),
                position: winit::dpi::PhysicalPosition::new(p.x as f64, p.y as f64),
            },
            winit::event::WindowEvent::MouseInput {
                device_id: winit::event::DeviceId::dummy(),
                state: winit::event::ElementState::Released,
                button: winit::event::MouseButton::Left,
            },
        ]
        .iter()
        .flat_map(|we| world.mirror.window_event(we))
        .collect();
        world.frame(release_events);
        assert_eq!(
            world.session.host.mask & LEFT,
            0,
            "physical release releases LEFT"
        );
        world.assert_pointer_released();
        world.clean_tap_sends_exact_pair();
    }

    #[test]
    fn hard_overlay_blocks_mouse_touch_and_pierces_release_then_recovers() {
        let mut world = CanvasWorld::new(1.0);
        let p = world.free_pos();
        // Start a drag so remote LEFT is held, then open clipboard overlay mid-drag.
        world.press_finger(1, p);
        world.active[0].x += 100.0;
        world.touch_motion(RawTouchAction::Move, 0, 0);
        assert_ne!(world.session.host.mask & LEFT, 0, "drag holds LEFT");

        world.clipboard_overlay = true;
        world.frame(vec![]); // gate edge must release remote buttons
        assert_eq!(world.session.host.mask, 0);
        assert!(world.gesture.local_contacts_empty());
        world.session.host.clear_edges();
        // Even if gesture events somehow arrive while blocked, channel refuses them.
        world.session.channel.send_actions(&[Action::Button {
            button: LEFT,
            down: true,
        }]);
        world.session.flush();
        assert_eq!(world.session.host.mask, 0);

        // Release finger while overlay is open (real Touch events still flow to egui).
        world.lift_finger(1, false);
        world.assert_pointer_released();
        assert_eq!(world.session.host.mask, 0);

        world.clipboard_overlay = false;
        world.frame(vec![]);
        world.clean_tap_sends_exact_pair();
    }

    #[test]
    fn randomized_cancel_and_overlay_interleavings_keep_any_down_and_remote_clean() {
        let mut seed = 0xC0FF_EE12_3456_789A_u64;
        for round in 0..24 {
            let mut world = CanvasWorld::new(if round % 2 == 0 { 1.0 } else { 2.75 });
            for _ in 0..120 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let op = (seed >> 32) % 10;
                match op {
                    0..=3 if world.active.len() < 5 => {
                        let id = ((seed & 0xff) + 1) as u64;
                        if world.active.iter().any(|p| p.id == id) {
                            continue;
                        }
                        let p = if (seed >> 8) % 4 == 0 {
                            world.hud().tool(1, 4).center()
                        } else {
                            world.free_pos()
                                + egui::vec2(
                                    ((seed >> 12) % 200) as f32 - 100.0,
                                    ((seed >> 20) % 120) as f32 - 60.0,
                                )
                        };
                        world.press_finger(id, p);
                    }
                    4 | 5 if !world.active.is_empty() => {
                        let index = (seed as usize) % world.active.len();
                        let delta = egui::vec2(
                            ((seed >> 12) % 41) as f32 - 20.0,
                            ((seed >> 24) % 41) as f32 - 20.0,
                        );
                        let p = egui::pos2(
                            (world.active[index].x as f32 + delta.x * world.pointers_ppp)
                                / world.pointers_ppp,
                            (world.active[index].y as f32 + delta.y * world.pointers_ppp)
                                / world.pointers_ppp,
                        );
                        world.active[index].x = p.x as f64 * world.pointers_ppp as f64;
                        world.active[index].y = p.y as f64 * world.pointers_ppp as f64;
                        world.touch_motion(RawTouchAction::Move, 0, 0);
                    }
                    6 if !world.active.is_empty() => {
                        let index = (seed as usize) % world.active.len();
                        let id = world.active[index].id;
                        world.lift_finger(id, false);
                    }
                    7 if !world.active.is_empty() => {
                        let index = (seed as usize) % world.active.len();
                        let id = world.active[index].id;
                        world.lift_finger(id, true);
                    }
                    8 => {
                        world.cancel_all();
                        world.assert_pointer_released();
                    }
                    _ => {
                        world.clipboard_overlay = !world.clipboard_overlay;
                        world.frame(vec![]);
                        if world.clipboard_overlay {
                            assert_eq!(world.session.host.mask, 0);
                        }
                    }
                }
                if world.active.is_empty() {
                    world.assert_pointer_released();
                    if !world.clipboard_overlay {
                        assert_eq!(world.session.host.mask, 0);
                    }
                }
            }
            world.cancel_all();
            world.clipboard_overlay = false;
            world.frame(vec![]);
            world.assert_pointer_released();
            world.assert_remote_clean();
            world.clean_tap_sends_exact_pair();
            let _ = world.gesture.local_contacts_empty();
        }
    }
}

// ---------------------------------------------------------------------------
// W-07 physical source routing (mouse / external touchpad / stylus / palm / finger)
// ---------------------------------------------------------------------------

pub const SOURCE_MOUSE: u32 = 0x0000_2002;
pub const SOURCE_MOUSE_RELATIVE: u32 = 0x0002_0004;
pub const SOURCE_TOUCHSCREEN: u32 = 0x0000_1002;
pub const SOURCE_STYLUS: u32 = 0x0000_4002;
pub const SOURCE_TOUCHPAD: u32 = 0x0010_0008;
pub const TOOL_FINGER: u32 = 1;
pub const TOOL_STYLUS: u32 = 2;
pub const TOOL_MOUSE: u32 = 3;
pub const TOOL_ERASER: u32 = 4;
pub const TOOL_PALM: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionClass {
    PhysicalMouse,
    ExternalTouchpad,
    Stylus,
    ScreenFinger,
    Palm,
    Other,
}

pub fn classify_motion(source: u32, tool: u32) -> MotionClass {
    if tool == TOOL_MOUSE || source == SOURCE_MOUSE || source == SOURCE_MOUSE_RELATIVE {
        MotionClass::PhysicalMouse
    } else if source == SOURCE_TOUCHPAD {
        MotionClass::ExternalTouchpad
    } else if tool == TOOL_PALM {
        MotionClass::Palm
    } else if tool == TOOL_STYLUS || tool == TOOL_ERASER || source == SOURCE_STYLUS {
        MotionClass::Stylus
    } else if source == SOURCE_TOUCHSCREEN || tool == TOOL_FINGER {
        MotionClass::ScreenFinger
    } else {
        MotionClass::Other
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GateEmission {
    /// Emit pointer position + button-state diff + wheel (physical mouse or degraded stylus).
    pub mouse_like: bool,
}

/// Tracks stylus priority, palm rejection, cancelled-id suppression and raw
/// `Trackpad` events with identical `plan_touch` cancel semantics (`0x20`, CANCEL).
#[derive(Default, Debug)]
pub struct SourceGate {
    stylus_active: bool,
    pen_swallowing: bool,
    tracked: Vec<TouchPoint>,
    suppressed: Vec<u64>,
}

impl SourceGate {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    #[cfg(test)]
    pub fn stylus_active(&self) -> bool {
        self.stylus_active
    }

    fn remove_suppressed(&mut self, id: u64) {
        self.suppressed.retain(|x| *x != id);
    }

    fn cancel_tracked(
        &mut self,
        touches: &mut TouchRouter,
        device_id: DeviceId,
        ppp: f32,
        time_ns: i64,
        raw: &mut Vec<crate::ui::trackpad::RawTouch>,
        emit: &mut impl FnMut(WindowEvent),
    ) {
        if !self.tracked.is_empty() {
            let tracked = self.tracked.clone();
            touches.motion(RawTouchAction::Cancel, 0, 0, &tracked, device_id, ppp, emit);
            for point in &tracked {
                if !self.suppressed.contains(&point.id) {
                    self.suppressed.push(point.id);
                }
            }
            self.tracked.clear();
        }
        touches.reset();
        raw.push(crate::ui::trackpad::RawTouch {
            id: 0,
            kind: crate::ui::trackpad::RawKind::CancelAll,
            px: egui::pos2(0.0, 0.0),
            time_ns,
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn process(
        &mut self,
        class: MotionClass,
        action: RawTouchAction,
        flags: u32,
        pointer_index: usize,
        pointers: &[TouchPoint],
        has_palm: bool,
        time_ns: i64,
        touches: &mut TouchRouter,
        device_id: DeviceId,
        pixels_per_point: f32,
        raw: &mut Vec<crate::ui::trackpad::RawTouch>,
        emit: &mut impl FnMut(WindowEvent),
    ) -> GateEmission {
        use crate::ui::trackpad::RawKind as R;
        let mut emit_win = |e: WindowEvent| emit(e);
        match class {
            MotionClass::PhysicalMouse => {
                return GateEmission { mouse_like: true };
            }
            MotionClass::ExternalTouchpad => {
                return GateEmission::default();
            }
            MotionClass::Stylus => {
                if matches!(action, RawTouchAction::Down | RawTouchAction::PointerDown) {
                    self.stylus_active = true;
                    self.cancel_tracked(
                        touches,
                        device_id,
                        pixels_per_point,
                        time_ns,
                        raw,
                        &mut emit_win,
                    );
                    self.pen_swallowing = true;
                } else if matches!(action, RawTouchAction::Up | RawTouchAction::Cancel) {
                    self.stylus_active = false;
                    self.pen_swallowing = false;
                }
                // Caller maps Stylus -> HoverEnter/HoverExit/Move explicitly via stylus_action helper.
                return GateEmission { mouse_like: true };
            }
            _ => {}
        }

        if class == MotionClass::Palm || has_palm {
            self.cancel_tracked(
                touches,
                device_id,
                pixels_per_point,
                time_ns,
                raw,
                &mut emit_win,
            );
            for point in pointers {
                if !point.palm && !self.suppressed.contains(&point.id) {
                    self.suppressed.push(point.id);
                }
            }
            return GateEmission::default();
        }

        if class != MotionClass::ScreenFinger {
            return GateEmission::default();
        }

        if self.stylus_active {
            if !self.pen_swallowing {
                self.pen_swallowing = true;
                self.cancel_tracked(
                    touches,
                    device_id,
                    pixels_per_point,
                    time_ns,
                    raw,
                    &mut emit_win,
                );
            }
            for point in pointers {
                if !point.palm && !self.suppressed.contains(&point.id) {
                    self.suppressed.push(point.id);
                }
            }
            return GateEmission::default();
        }
        self.pen_swallowing = false;

        // Drop suppressed ids once their terminal phase passes.
        for (index, phase) in plan_touch(action, flags, pointer_index, pointers.len()) {
            if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                let id = pointers[index].id;
                self.remove_suppressed(id);
            }
        }
        let skip: Vec<u64> = pointers
            .iter()
            .filter(|p| self.suppressed.contains(&p.id))
            .map(|p| p.id)
            .collect();

        touches.motion_except(
            action,
            flags,
            pointer_index,
            pointers,
            &skip,
            device_id,
            pixels_per_point,
            &mut emit_win,
        );

        for (index, phase) in plan_touch(action, flags, pointer_index, pointers.len()) {
            let point = pointers[index];
            if point.palm || skip.contains(&point.id) {
                continue;
            }
            let kind = match phase {
                TouchPhase::Started => R::Down,
                TouchPhase::Moved => R::Move,
                TouchPhase::Ended => R::Up,
                TouchPhase::Cancelled => R::Cancel,
            };
            raw.push(crate::ui::trackpad::RawTouch {
                id: point.id,
                kind,
                px: egui::pos2(point.x as f32, point.y as f32),
                time_ns,
            });
            match phase {
                TouchPhase::Started => {
                    if let Some(existing) = self.tracked.iter_mut().find(|p| p.id == point.id) {
                        *existing = point;
                    } else {
                        self.tracked.push(point);
                    }
                }
                TouchPhase::Moved => {
                    if let Some(existing) = self.tracked.iter_mut().find(|p| p.id == point.id) {
                        *existing = point;
                    }
                }
                TouchPhase::Ended | TouchPhase::Cancelled => {
                    self.tracked.retain(|p| p.id != point.id);
                }
            }
        }

        GateEmission::default()
    }

    /// Stylus-specific entry point that knows hover enter/exit vs tip contact.
    #[allow(clippy::too_many_arguments)]
    pub fn process_stylus_hover(
        &mut self,
        action_is_hover_end: bool,
        action_is_hover: bool,
        time_ns: i64,
        touches: &mut TouchRouter,
        device_id: DeviceId,
        pixels_per_point: f32,
        raw: &mut Vec<crate::ui::trackpad::RawTouch>,
        emit: &mut impl FnMut(WindowEvent),
    ) {
        if action_is_hover_end {
            self.stylus_active = false;
            self.pen_swallowing = false;
        } else if action_is_hover {
            if !self.stylus_active {
                self.stylus_active = true;
                self.cancel_tracked(touches, device_id, pixels_per_point, time_ns, raw, emit);
            }
        }
    }
}

#[cfg(test)]
mod w07_source_tests {
    use super::*;
    use crate::ui::trackpad::{RawKind, RawTouch};
    use winit::event::TouchPhase as WPhase;

    fn pts(list: &[(u64, f64, f64, bool)]) -> Vec<TouchPoint> {
        list.iter()
            .map(|&(id, x, y, palm)| TouchPoint { id, x, y, palm })
            .collect()
    }

    #[test]
    fn four_way_classify_motion_matrix() {
        assert_eq!(
            classify_motion(SOURCE_MOUSE, TOOL_FINGER),
            MotionClass::PhysicalMouse
        );
        assert_eq!(
            classify_motion(SOURCE_TOUCHSCREEN, TOOL_MOUSE),
            MotionClass::PhysicalMouse
        );
        assert_eq!(
            classify_motion(SOURCE_TOUCHPAD, TOOL_FINGER),
            MotionClass::ExternalTouchpad
        );
        assert_eq!(
            classify_motion(SOURCE_TOUCHSCREEN, TOOL_STYLUS),
            MotionClass::Stylus
        );
        assert_eq!(
            classify_motion(SOURCE_STYLUS, TOOL_STYLUS),
            MotionClass::Stylus
        );
        assert_eq!(
            classify_motion(SOURCE_TOUCHSCREEN, TOOL_PALM),
            MotionClass::Palm
        );
        assert_eq!(
            classify_motion(SOURCE_TOUCHSCREEN, TOOL_FINGER),
            MotionClass::ScreenFinger
        );
    }

    #[test]
    fn stylus_priority_cancels_finger_and_blocks_palm_clicks() {
        let mut gate = SourceGate::default();
        let mut touches = TouchRouter::default();
        let mut mirror = test_mirror::EguiWinitWindowMirror::default();
        let mut raw = Vec::<RawTouch>::new();
        let mut win = Vec::new();

        // Finger down goes to egui and raw.
        gate.process(
            MotionClass::ScreenFinger,
            RawTouchAction::Down,
            0,
            0,
            &pts(&[(1, 100.0, 100.0, false)]),
            false,
            1_000_000_000,
            &mut touches,
            DeviceId::dummy(),
            1.0,
            &mut raw,
            &mut |e| win.push(e),
        );
        for e in &win {
            for ev in mirror.window_event(e) {
                if let egui::Event::PointerButton { pressed, .. } = ev {
                    assert!(pressed);
                }
            }
        }
        assert!(raw.iter().any(|r| r.kind == RawKind::Down));

        // Stylus hover/down cancels tracked finger, pushes raw CancelAll, no click on release.
        win.clear();
        raw.clear();
        let p_st = pts(&[(9, 120.0, 120.0, false)]);
        gate.process(
            MotionClass::Stylus,
            RawTouchAction::Down,
            0,
            0,
            &p_st,
            false,
            1_010_000_000,
            &mut touches,
            DeviceId::dummy(),
            1.0,
            &mut raw,
            &mut |e| win.push(e),
        );
        gate.process_stylus_hover(
            false,
            true,
            1_010_000_000,
            &mut touches,
            DeviceId::dummy(),
            1.0,
            &mut raw,
            &mut |e| win.push(e),
        );
        assert!(raw.iter().any(|r| r.kind == RawKind::CancelAll));
        assert!(
            win.iter()
                .any(|e| matches!(e, WindowEvent::Touch(t) if t.phase == WPhase::Cancelled))
        );

        // Palm/finger touch while stylus active is swallowed: zero egui Touch, zero Down raw.
        win.clear();
        raw.clear();
        gate.process(
            MotionClass::ScreenFinger,
            RawTouchAction::Down,
            0,
            0,
            &pts(&[(1, 100.0, 100.0, false), (5, 10.0, 10.0, true)]),
            true,
            1_020_000_000,
            &mut touches,
            DeviceId::dummy(),
            1.0,
            &mut raw,
            &mut |e| win.push(e),
        );
        assert!(win.iter().all(|e| !matches!(e, WindowEvent::Touch(_))));
        assert!(raw.iter().all(|r| r.kind != RawKind::Down));
        assert!(gate.stylus_active());
    }

    #[test]
    fn palm_cancel_all_and_flag_0x20_emit_raw_cancel_never_up() {
        let mut gate = SourceGate::default();
        let mut touches = TouchRouter::default();
        let mut raw = Vec::new();
        // Finger down then FLAG_CANCELED pointer up: raw gets Cancel, never Up.
        gate.process(
            MotionClass::ScreenFinger,
            RawTouchAction::Down,
            0,
            0,
            &pts(&[(1, 50.0, 50.0, false)]),
            false,
            10_000_000,
            &mut touches,
            DeviceId::dummy(),
            1.0,
            &mut raw,
            &mut |_| {},
        );
        raw.clear();
        gate.process(
            MotionClass::ScreenFinger,
            RawTouchAction::PointerUp,
            FLAG_CANCELED,
            0,
            &pts(&[(1, 50.0, 50.0, false)]),
            false,
            20_000_000,
            &mut touches,
            DeviceId::dummy(),
            1.0,
            &mut raw,
            &mut |_| {},
        );
        assert_eq!(raw.len(), 1);
        assert_eq!(
            raw[0].kind,
            RawKind::Cancel,
            "FLAG_CANCELED never becomes raw Up"
        );

        // Palm alone is cancelled without egui Touch.
        raw.clear();
        let mut win = Vec::new();
        gate.process(
            MotionClass::Palm,
            RawTouchAction::Down,
            0,
            0,
            &pts(&[(7, 10.0, 10.0, true)]),
            true,
            30_000_000,
            &mut touches,
            DeviceId::dummy(),
            1.0,
            &mut raw,
            &mut |e| win.push(e),
        );
        assert!(
            win.iter()
                .all(|e| !matches!(e, WindowEvent::Touch(t) if t.phase == WPhase::Started))
        );
        assert!(raw.iter().any(|r| r.kind == RawKind::CancelAll));
    }
}

#[cfg(test)]
mod w09_physical_single_route_tests {
    use super::*;

    #[test]
    fn hardware_keys_when_remote_bar_open_never_leak_unhandled() {
        for code in [29u32, 30, 7, 55, 66, 67, 61, 112, 160, 111, 131] {
            let usage = crate::keyboard::physical(code);
            let d = key_disposition(
                code == 4,
                code == 111,
                false,
                true,
                false,
                0,
                true,
                false,
                usage,
            );
            // Every outcome must be consumed by native android_input (InputStatus::Handled).
            assert!(
                matches!(
                    d,
                    KeyDisposition::Forward { .. } | KeyDisposition::Swallow | KeyDisposition::Back
                ),
                "code {code} leaked to Java: {d:?}"
            );
            if code != 111 {
                assert_ne!(d, KeyDisposition::Back);
            }
        }
    }

    #[test]
    fn java_ime_delegate_gate_is_disjoint_from_hardware_device_ids() {
        for hardware_device in [0, 1, 2, 7, 19] {
            assert!(!java_ime_delegate_key_allowed(hardware_device));
        }
        assert!(java_ime_delegate_key_allowed(VIRTUAL_KEYBOARD_DEVICE_ID));
    }
}
