//! winit 0.30 on Android translates all pointers to fingers, loses hover,
//! wheel and button masks, and egui filters modifier-only keys. Read the
//! NativeActivity queue at NewEvents, before that translation, only while
//! the viewer is open. Outside it, winit owns input as usual.
use crate::control::{ControlChannel, State};
use crate::input_router::{RawTouchAction, TouchPoint, TouchRouter};
use eframe::{EframeWinitApplication, UserEvent};
use std::{cell::RefCell, rc::Rc, sync::Weak};
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalPosition,
    event::{
        DeviceId, ElementState, MouseButton, MouseScrollDelta, StartCause, TouchPhase, WindowEvent,
    },
    event_loop::ActiveEventLoop,
    platform::android::{
        ActiveEventLoopExtAndroid,
        activity::{
            InputStatus,
            input::{
                Axis, InputEvent, KeyAction, Keycode, MotionAction, MotionEvent, Source, ToolType,
            },
        },
    },
    window::WindowId,
};

#[derive(Default)]
pub struct Viewer {
    pub window: Option<WindowId>,
    pub control: Weak<ControlChannel>,
    pub input_blocked: bool,
    pub pixels_per_point: f32,
    /// Pending Back presses observed from the native input queue.
    pub back: u32,
}
pub type Shared = Rc<RefCell<Viewer>>;

pub struct Events<'a> {
    pub app: EframeWinitApplication<'a>,
    pub viewer: Shared,
    pub buttons: u32,
    pub touches: TouchRouter,
}

fn raw_action(action: MotionAction) -> RawTouchAction {
    match action {
        MotionAction::Down => RawTouchAction::Down,
        MotionAction::PointerDown => RawTouchAction::PointerDown,
        MotionAction::Up => RawTouchAction::Up,
        MotionAction::PointerUp => RawTouchAction::PointerUp,
        MotionAction::Cancel => RawTouchAction::Cancel,
        MotionAction::Move => RawTouchAction::Move,
        _ => RawTouchAction::Other,
    }
}

fn motion(
    event: &MotionEvent<'_>,
    buttons: &mut u32,
    touches: &mut TouchRouter,
    pixels_per_point: f32,
    mut emit: impl FnMut(WindowEvent),
) {
    use MotionAction as A;
    let device_id = DeviceId::dummy(); // Android has a single root viewport.
    let Some(first) = event.pointers().next() else {
        return;
    };
    if event.source() == Source::Mouse || first.tool_type() == ToolType::Mouse {
        let action = event.action();
        if matches!(action, A::HoverExit | A::Cancel) {
            // HOVER_EXIT also precedes DOWN; never synthesize a release
            // in the middle of a drag just for leaving hover mode.
            if action == A::Cancel || *buttons == 0 {
                *buttons = 0;
                emit(WindowEvent::CursorLeft { device_id });
            }
            return;
        }
        emit(WindowEvent::CursorMoved {
            device_id,
            position: PhysicalPosition::new(first.x().into(), first.y().into()),
        });
        let next = event.button_state().0;
        // Android can send both DOWN/UP and BUTTON_PRESS/RELEASE.
        for (mask, button) in [
            (1, MouseButton::Left),
            (2, MouseButton::Right),
            (4, MouseButton::Middle),
            (8, MouseButton::Back),
            (16, MouseButton::Forward),
        ] {
            if (*buttons ^ next) & mask != 0 {
                let state = if next & mask != 0 {
                    ElementState::Pressed
                } else {
                    ElementState::Released
                };
                emit(WindowEvent::MouseInput {
                    device_id,
                    state,
                    button,
                });
            }
        }
        *buttons = next;
        if action == A::Scroll {
            let delta = MouseScrollDelta::LineDelta(
                first.axis_value(Axis::Hscroll),
                first.axis_value(Axis::Vscroll),
            );
            emit(WindowEvent::MouseWheel {
                device_id,
                delta,
                phase: TouchPhase::Moved,
            });
        }
        return;
    }
    let pointers: Vec<TouchPoint> = event
        .pointers()
        .map(|p| TouchPoint {
            id: p.pointer_id() as u64,
            x: p.x().into(),
            y: p.y().into(),
            palm: p.tool_type() == ToolType::Palm,
        })
        .collect();
    touches.motion(
        raw_action(event.action()),
        event.flags().0,
        event.pointer_index(),
        &pointers,
        device_id,
        pixels_per_point,
        &mut emit,
    );
}

impl Events<'_> {
    fn release(&mut self) {
        self.buttons = 0;
        self.touches.reset();
        let mut route = self.viewer.borrow_mut();
        if let Some(control) = route.control.upgrade() {
            control.release_inputs();
        }
        route.window = None;
        route.control = Weak::new();
    }
}

impl ApplicationHandler<UserEvent> for Events<'_> {
    fn new_events(&mut self, el: &ActiveEventLoop, cause: StartCause) {
        self.app.new_events(el, cause);
        let Some(window) = self.viewer.borrow().window else {
            self.buttons = 0;
            self.touches.reset();
            return;
        };
        let (control, input_blocked, ppp) = {
            let route = self.viewer.borrow();
            (
                route.control.upgrade(),
                route.input_blocked,
                if route.pixels_per_point > 0.0 {
                    route.pixels_per_point
                } else {
                    1.0
                },
            )
        };
        let Ok(mut input) = el.android_app().input_events_iter() else {
            return;
        };
        let mut back = 0u32;
        while input.next(|event| {
            match event {
                InputEvent::MotionEvent(e) => {
                    motion(e, &mut self.buttons, &mut self.touches, ppp, |e| {
                        self.app.window_event(el, window, e)
                    });
                }
                InputEvent::KeyEvent(e) => {
                    let code = e.key_code();
                    let driving = control.as_ref().filter(|c| c.state() == State::Holding);
                    let blocked =
                        input_blocked || control.as_ref().is_some_and(|c| c.input_blocked());
                    let disposition = crate::input_router::key_disposition(
                        code == Keycode::Back,
                        code == Keycode::Escape,
                        e.source() == Source::Mouse,
                        e.action() == KeyAction::Down,
                        e.action() == KeyAction::Up,
                        e.repeat_count(),
                        driving.is_some(),
                        blocked,
                        crate::keyboard::physical(code.into()),
                    );
                    match disposition {
                        crate::input_router::KeyDisposition::Back => {
                            back = back.saturating_add(1);
                        }
                        crate::input_router::KeyDisposition::Forward {
                            usage,
                            down,
                            repeat,
                        } => {
                            if let Some(control) = driving {
                                control.physical_key(usage, down, repeat);
                            }
                        }
                        crate::input_router::KeyDisposition::Swallow => {
                            return InputStatus::Handled;
                        }
                        crate::input_router::KeyDisposition::Unhandled => {
                            return InputStatus::Unhandled;
                        }
                    }
                }
                _ => return InputStatus::Unhandled,
            }
            InputStatus::Handled
        }) {}
        if back > 0 {
            {
                let mut route = self.viewer.borrow_mut();
                route.back = route.back.saturating_add(back);
            }
            self.app
                .window_event(el, window, WindowEvent::RedrawRequested);
        }
    }
    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if matches!(event, WindowEvent::Focused(false)) {
            self.release();
        }
        self.app.window_event(el, id, event);
    }
    fn user_event(&mut self, el: &ActiveEventLoop, event: UserEvent) {
        self.app.user_event(el, event);
    }
    fn resumed(&mut self, el: &ActiveEventLoop) {
        self.app.resumed(el);
    }
    fn suspended(&mut self, el: &ActiveEventLoop) {
        self.release();
        self.app.suspended(el);
    }
    fn exiting(&mut self, el: &ActiveEventLoop) {
        self.release();
        self.app.exiting(el);
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        self.app.about_to_wait(el);
    }
    fn memory_warning(&mut self, el: &ActiveEventLoop) {
        self.app.memory_warning(el);
    }
}
