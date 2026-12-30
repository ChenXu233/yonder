//! winit 0.30 on Android translates all pointers to fingers, loses hover,
//! wheel and button masks, and egui filters modifier-only keys. Read the
//! NativeActivity queue at NewEvents, before that translation, only while
//! the viewer is open. Outside it, winit owns input as usual.
//!
//! Four physical sources are kept strictly separate:
//! - `Source::Mouse` / `ToolType::Mouse`: independent physical pointer branch.
//! - `Source::Touchpad`: external touchpad pointer/scroll stream, never the phone
//!   software-trackpad state machine.
//! - `ToolType::Stylus`: pen priority over fingers; while pen hover/contact is
//!   active, finger/palm touches cannot click or jump the cursor. Without remote
//!   `PEN` negotiation the pen degrades to absolute mouse position + button edges.
//! - Screen fingers: feed both egui (`TouchRouter`) for local HUD controls and a
//!   hardware-`eventTime` raw queue for the active touch state machine.

use crate::control::{ControlChannel, State};
use crate::input_router::{
    MotionClass, RawTouchAction, SourceGate, TouchPoint, TouchRouter, classify_motion,
};
use crate::ui::trackpad::{RawBatch, RawQueue, RawTouch, TouchParams};
use eframe::{EframeWinitApplication, UserEvent};
use std::time::{Duration, Instant};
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

pub struct Viewer {
    pub window: Option<WindowId>,
    pub control: Weak<ControlChannel>,
    pub input_blocked: bool,
    pub touch_isolated: bool,
    pub pixels_per_point: f32,
    /// Pending Back presses observed from the native input queue.
    pub back: u32,
    pub raw_touch: RawQueue,
    pub touch_params: TouchParams,
    pub touch_params_need_load: bool,
    pub params_updated: bool,
    pub params_loaded_at: Option<Instant>,
}

impl Default for Viewer {
    fn default() -> Self {
        Self {
            window: None,
            control: Weak::new(),
            input_blocked: false,
            touch_isolated: false,
            pixels_per_point: 0.0,
            back: 0,
            raw_touch: RawQueue::default(),
            touch_params: TouchParams::default(),
            touch_params_need_load: true,
            params_updated: true,
            params_loaded_at: None,
        }
    }
}

impl Viewer {
    pub fn take_raw_batch(&mut self) -> RawBatch {
        let (events, overflowed) = self.raw_touch.take_events();
        let params = if self.params_updated {
            self.params_updated = false;
            Some(self.touch_params)
        } else {
            None
        };
        RawBatch {
            events,
            overflowed,
            params,
        }
    }

    pub fn clear_raw(&mut self) {
        self.raw_touch.clear();
    }
}

pub type Shared = Rc<RefCell<Viewer>>;

pub struct Events<'a> {
    pub app: EframeWinitApplication<'a>,
    pub viewer: Shared,
    pub buttons: u32,
    pub pen_buttons: u32,
    pub touches: TouchRouter,
    pub sources: SourceGate,
    /// Deferred `WindowEvent::Focused(false)` for the main window while native
    /// `FieldOverlay` child panel windows may own window focus. Only a child
    /// panel gaining focus moves `mCurrentFocus`; backgrounding also drops panel
    /// window focus, which then flushes this deferred event on `about_to_wait`.
    pub pending_focus_lost: Option<WindowId>,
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

/// Pointer-position + button-delta + wheel emission shared by physical mouse
/// and stylus-as-mouse (pen has no remote PEN channel negotiated yet).
fn emit_mouse_like(
    event: &MotionEvent<'_>,
    x: f64,
    y: f64,
    force_primary_down: bool,
    force_primary_up: bool,
    buttons: &mut u32,
    device_id: DeviceId,
    emit: &mut impl FnMut(WindowEvent),
) {
    use MotionAction as A;
    let action = event.action();
    if matches!(action, A::HoverExit) {
        if *buttons == 0 {
            *buttons = 0;
            emit(WindowEvent::CursorLeft { device_id });
        }
        return;
    }
    if action == A::Cancel {
        if *buttons != 0 {
            emit(WindowEvent::CursorLeft { device_id });
            for (mask, button) in [
                (1, MouseButton::Left),
                (2, MouseButton::Right),
                (4, MouseButton::Middle),
                (8, MouseButton::Back),
                (16, MouseButton::Forward),
            ] {
                if *buttons & mask != 0 {
                    emit(WindowEvent::MouseInput {
                        device_id,
                        state: ElementState::Released,
                        button,
                    });
                }
            }
        }
        *buttons = 0;
        return;
    }
    emit(WindowEvent::CursorMoved {
        device_id,
        position: PhysicalPosition::new(x, y),
    });
    let mut next = event.button_state().0;
    if force_primary_down {
        next |= 1;
    }
    if force_primary_up {
        next &= !1;
    }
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
            first_axis(event, Axis::Hscroll),
            first_axis(event, Axis::Vscroll),
        );
        emit(WindowEvent::MouseWheel {
            device_id,
            delta,
            phase: TouchPhase::Moved,
        });
    }
}

fn first_axis(event: &MotionEvent<'_>, axis: Axis) -> f32 {
    event
        .pointers()
        .next()
        .map(|p| p.axis_value(axis))
        .unwrap_or(0.0)
}

#[allow(clippy::too_many_arguments)]
fn motion(
    event: &MotionEvent<'_>,
    buttons: &mut u32,
    pen_buttons: &mut u32,
    touches: &mut TouchRouter,
    sources: &mut SourceGate,
    pixels_per_point: f32,
    raw: &mut Vec<RawTouch>,
    mut emit: impl FnMut(WindowEvent),
) {
    use MotionAction as A;
    let device_id = DeviceId::dummy(); // Android has a single root viewport.
    let Some(first) = event.pointers().next() else {
        return;
    };
    let maction = event.action();
    let action = raw_action(maction);
    let flags = event.flags().0;
    // `event.event_time()` comes from NDK `AMotionEvent_getEventTime` in
    // milliseconds; Trackpad runs on integer nanoseconds.
    let time_ns = event.event_time().saturating_mul(1_000_000);
    let has_stylus = event
        .pointers()
        .any(|p| matches!(p.tool_type(), ToolType::Stylus | ToolType::Eraser));
    let has_palm = event.pointers().any(|p| p.tool_type() == ToolType::Palm);

    if event.source() == Source::Mouse || first.tool_type() == ToolType::Mouse {
        // Physical mouse: independent branch, never enters touch/trackpad FSM.
        emit_mouse_like(
            event,
            first.x().into(),
            first.y().into(),
            false,
            false,
            buttons,
            device_id,
            &mut emit,
        );
        if maction == A::HoverExit && *buttons != 0 {
            // Keep prior W-01 behavior: HOVER_EXIT never synthesizes release mid-drag.
        }
        return;
    }

    if event.source() == Source::Touchpad {
        // External touchpad bare finger / hover stream: pointer position and wheel
        // only; never emit Touch or RawTouch to the phone software trackpad.
        if maction == A::Scroll {
            let delta = MouseScrollDelta::LineDelta(
                first_axis(event, Axis::Hscroll),
                first_axis(event, Axis::Vscroll),
            );
            emit(WindowEvent::MouseWheel {
                device_id,
                delta,
                phase: TouchPhase::Moved,
            });
        } else if !matches!(maction, A::HoverExit | A::Cancel) {
            emit(WindowEvent::CursorMoved {
                device_id,
                position: PhysicalPosition::new(first.x().into(), first.y().into()),
            });
        }
        return;
    }

    if has_stylus {
        // Pen priority: cancel/suppress fingers, degrade pen to mouse position + click.
        let is_hover = matches!(maction, A::HoverEnter | A::HoverMove);
        let is_hover_end = maction == A::HoverExit;
        sources.process_stylus_hover(
            is_hover_end,
            is_hover,
            time_ns,
            touches,
            device_id,
            pixels_per_point,
            raw,
            &mut emit,
        );
        let _ = sources.process(
            MotionClass::Stylus,
            action,
            flags,
            event.pointer_index(),
            &[],
            false,
            time_ns,
            touches,
            device_id,
            pixels_per_point,
            raw,
            &mut emit,
        );
        let sp = event
            .pointers()
            .find(|p| matches!(p.tool_type(), ToolType::Stylus | ToolType::Eraser))
            .unwrap_or(first);
        emit_mouse_like(
            event,
            sp.x().into(),
            sp.y().into(),
            maction == A::Down,
            maction == A::Up,
            pen_buttons,
            device_id,
            &mut emit,
        );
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
    let class = if has_palm {
        MotionClass::Palm
    } else {
        classify_motion(u32::from(event.source()), u32::from(first.tool_type()))
    };
    let decision = sources.process(
        class,
        action,
        flags,
        event.pointer_index(),
        &pointers,
        has_palm,
        time_ns,
        touches,
        device_id,
        pixels_per_point,
        raw,
        &mut emit,
    );
    if decision.mouse_like {
        emit_mouse_like(
            event,
            first.x().into(),
            first.y().into(),
            false,
            false,
            pen_buttons,
            device_id,
            &mut emit,
        );
    }
}

impl Events<'_> {
    fn release(&mut self) {
        self.buttons = 0;
        self.pen_buttons = 0;
        self.touches.reset();
        self.sources.reset();
        let mut route = self.viewer.borrow_mut();
        route.raw_touch.clear();
        route.touch_params_need_load = true;
        if let Some(control) = route.control.upgrade() {
            control.release_inputs();
        }
        route.window = None;
        route.control = Weak::new();
    }

    fn refresh_touch_params(&self) {
        let current = self.viewer.borrow().touch_params;
        let loaded = load_touch_params(current);
        let mut route = self.viewer.borrow_mut();
        route.touch_params = loaded;
        route.touch_params_need_load = false;
        route.params_updated = true;
        route.params_loaded_at = Some(Instant::now());
    }
}

/// Read `android.view.ViewConfiguration` values with exact static/instance JNI
/// signatures; every call checks/clears exceptions and falls back on bad values.
#[cfg(target_os = "android")]
fn load_touch_params(prev: TouchParams) -> TouchParams {
    use jni::objects::{JObject, JValue};
    use jni::{jni_sig, jni_str};

    let native = crate::intent::installed();
    if native.vm.is_null() || native.activity.is_null() {
        return prev.sane();
    }
    // SAFETY: process-lifetime NativeActivity pointers, same source as haptics.rs.
    let vm = unsafe { jni::JavaVM::from_raw(native.vm.cast()) };
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<TouchParams> {
        let activity = unsafe { JObject::from_raw(env, native.activity.cast()) };
        let vc = env
            .call_static_method(
                jni_str!("android/view/ViewConfiguration"),
                jni_str!("get"),
                jni_sig!("(Landroid/content/Context;)Landroid/view/ViewConfiguration;"),
                &[JValue::Object(&activity)],
            )?
            .l()?;
        if vc.is_null() {
            return Ok(prev);
        }
        let slop = env
            .call_method(&vc, jni_str!("getScaledTouchSlop"), jni_sig!("()I"), &[])
            .and_then(|v| v.i())?;
        let dslop = match env
            .call_method(
                &vc,
                jni_str!("getScaledDoubleTapSlop"),
                jni_sig!("()I"),
                &[],
            )
            .and_then(|v| v.i())
        {
            Ok(value) => value,
            Err(_) => {
                let _ = env.exception_clear();
                (slop * 2) as i32
            }
        };
        let dtime = match env
            .call_static_method(
                jni_str!("android/view/ViewConfiguration"),
                jni_str!("getDoubleTapTimeout"),
                jni_sig!("()I"),
                &[],
            )
            .and_then(|v| v.i())
        {
            Ok(value) => value,
            Err(_) => {
                let _ = env.exception_clear();
                300
            }
        };
        let ltime = match env
            .call_static_method(
                jni_str!("android/view/ViewConfiguration"),
                jni_str!("getLongPressTimeout"),
                jni_sig!("()I"),
                &[],
            )
            .and_then(|v| v.i())
        {
            Ok(value) => value,
            Err(_) => {
                let _ = env.exception_clear();
                500
            }
        };
        Ok(TouchParams {
            touch_slop_px: slop as f32,
            double_tap_slop_px: dslop as f32,
            double_tap_timeout_ms: if dtime > 0 { dtime as u64 } else { 300 },
            long_press_timeout_ms: if ltime > 0 { ltime as u64 } else { 500 },
            min_double_tap_interval_ms: 40,
        })
    });
    match result {
        Ok(params) => params.sane(),
        _ => {
            let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
                env.exception_clear();
                Ok(())
            });
            prev.sane()
        }
    }
}

impl ApplicationHandler<UserEvent> for Events<'_> {
    fn new_events(&mut self, el: &ActiveEventLoop, cause: StartCause) {
        self.app.new_events(el, cause);
        let Some(window) = self.viewer.borrow().window else {
            self.buttons = 0;
            self.pen_buttons = 0;
            self.touches.reset();
            self.sources.reset();
            return;
        };
        let (control, input_blocked, ppp, need_params) = {
            let route = self.viewer.borrow();
            let stale = route
                .params_loaded_at
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(1));
            (
                route.control.upgrade(),
                route.input_blocked,
                if route.pixels_per_point > 0.0 {
                    route.pixels_per_point
                } else {
                    1.0
                },
                route.touch_params_need_load || stale,
            )
        };
        if need_params {
            self.refresh_touch_params();
        }
        let Ok(mut input) = el.android_app().input_events_iter() else {
            return;
        };
        let mut back = 0u32;
        let mut raw_local: Vec<RawTouch> = Vec::new();
        let viewer_for_filter = self.viewer.clone();
        let app = &mut self.app;
        let touches = &mut self.touches;
        let sources = &mut self.sources;
        let buttons = &mut self.buttons;
        let pen_buttons = &mut self.pen_buttons;
        while input.next(|event| {
            match event {
                InputEvent::MotionEvent(e) => {
                    // W-14 P4: isolate touch exploration fingers before remote motion
                    // handling touches TouchRouter/SourceGate/remote. Physical mouse never isolated.
                    let isolated = viewer_for_filter.borrow().touch_isolated;
                    let is_mouse_source = e.source() == Source::Mouse
                        || e.pointers()
                            .next()
                            .is_some_and(|p| p.tool_type() == ToolType::Mouse);
                    if !crate::a11y_core::motion_should_forward(isolated, is_mouse_source) {
                        return InputStatus::Handled;
                    }
                    motion(
                        e,
                        buttons,
                        pen_buttons,
                        touches,
                        sources,
                        ppp,
                        &mut raw_local,
                        |e| app.window_event(el, window, e),
                    );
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
                                // Route through serial keyboard FIFO (UP pierces inside
                                // enqueue_remote_key) and never deliver to Java a second time.
                                let _ = control.enqueue_remote_key(usage, down, repeat);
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
        if !raw_local.is_empty() {
            self.viewer.borrow_mut().raw_touch.extend(raw_local);
        }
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
            self.pending_focus_lost = Some(id);
            return;
        } else if matches!(
            event,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
        ) {
            self.viewer.borrow_mut().touch_params_need_load = true;
        } else if matches!(event, WindowEvent::Focused(true)) {
            self.pending_focus_lost = None;
        }
        self.app.window_event(el, id, event);
    }
    fn user_event(&mut self, el: &ActiveEventLoop, event: UserEvent) {
        self.app.user_event(el, event);
    }
    fn resumed(&mut self, el: &ActiveEventLoop) {
        self.viewer.borrow_mut().touch_params_need_load = true;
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
        if let Some(id) = self.pending_focus_lost {
            if !crate::overlay_bridge::is_local_panel_window_focused() {
                self.pending_focus_lost = None;
                self.release();
                self.app.window_event(el, id, WindowEvent::Focused(false));
            }
        }
        self.app.about_to_wait(el);
    }
    fn memory_warning(&mut self, el: &ActiveEventLoop) {
        self.app.memory_warning(el);
    }
}
