//! winit 0.30 on Android translates all pointers to fingers, loses hover,
//! wheel and button masks, and egui filters modifier-only keys. Read the
//! NativeActivity queue at NewEvents, before that translation, only while
//! the viewer is open. Outside it, winit owns input as usual.
use crate::control::{ControlChannel, State};
use eframe::{EframeWinitApplication, UserEvent};
use std::{cell::RefCell, rc::Rc, sync::Weak};
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalPosition,
    event::{
        DeviceId, ElementState, MouseButton, MouseScrollDelta, StartCause, Touch, TouchPhase,
        WindowEvent,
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
    pub back: bool,
}
pub type Shared = Rc<RefCell<Viewer>>;

pub struct Events<'a> {
    pub app: EframeWinitApplication<'a>,
    pub viewer: Shared,
    pub buttons: u32,
}

fn motion(event: &MotionEvent<'_>, buttons: &mut u32, mut emit: impl FnMut(WindowEvent)) {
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
    let phase = match event.action() {
        A::Down | A::PointerDown => TouchPhase::Started,
        A::Up | A::PointerUp => TouchPhase::Ended,
        A::Cancel => TouchPhase::Cancelled,
        A::Move => TouchPhase::Moved,
        _ => return,
    };
    for (index, p) in event.pointers().enumerate() {
        if matches!(phase, TouchPhase::Started | TouchPhase::Ended)
            && index != event.pointer_index()
        {
            continue;
        }
        emit(WindowEvent::Touch(Touch {
            device_id,
            phase,
            id: p.pointer_id() as u64,
            location: PhysicalPosition::new(p.x().into(), p.y().into()),
            force: None,
        }));
    }
}

impl Events<'_> {
    fn release(&mut self) {
        self.buttons = 0;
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
            return;
        };
        let control = self.viewer.borrow().control.upgrade();
        let Ok(mut input) = el.android_app().input_events_iter() else {
            return;
        };
        let mut back = false;
        while input.next(|event| {
            match event {
                InputEvent::MotionEvent(e) => motion(e, &mut self.buttons, |e| {
                    self.app.window_event(el, window, e)
                }),
                InputEvent::KeyEvent(e) => {
                    let code = e.key_code();
                    let down = e.action() == KeyAction::Down;
                    if !down && e.action() != KeyAction::Up {
                        return InputStatus::Unhandled;
                    }
                    if code == Keycode::Back && e.source() == Source::Mouse {
                        // Android also synthesizes BACK for a mouse side button.
                        return InputStatus::Handled;
                    }
                    let driving = control.as_ref().filter(|c| c.state() == State::Holding);
                    if code == Keycode::Back || (code == Keycode::Escape && driving.is_none()) {
                        if down && e.repeat_count() == 0 {
                            back = true;
                        }
                    } else if let (Some(control), Some(usage)) =
                        (driving, crate::keyboard::physical(code.into()))
                    {
                        control.physical_key(usage, down, e.repeat_count() > 0);
                    } else {
                        return InputStatus::Unhandled;
                    }
                }
                _ => return InputStatus::Unhandled,
            }
            InputStatus::Handled
        }) {}
        if back {
            self.viewer.borrow_mut().back = true;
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
