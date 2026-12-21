//! Consume RAWMOUSE transitions directly, without winit's per-packet final-state
//! reduction. Wheel input uses the window path, including precision touchpads.
use crate::i18n::t;
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::Pointer::{
    POINTER_FLAG_CANCELED, POINTER_FLAG_DOWN, POINTER_FLAG_INCONTACT, POINTER_FLAG_INRANGE,
    POINTER_FLAG_UP, POINTER_PEN_INFO, POINTER_TOUCH_INFO,
};
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTHEADER, RAWMOUSE, RID_HEADER, RID_INPUT,
    RIM_TYPEMOUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, MSG, PostMessageW, WM_INPUT, WM_INPUT_DEVICE_CHANGE,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEMOVE, WM_NULL, WM_POINTERDOWN, WM_POINTERLEAVE, WM_POINTERUP, WM_POINTERUPDATE,
    WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDBLCLK, WM_XBUTTONDOWN, WM_XBUTTONUP,
};
use winit::event_loop::ActiveEventLoop;
use winit::window::{Cursor, CursorGrabMode, CursorIcon, CustomCursor, Window};

use super::windows_presenter::title_bar_height_pixels;
use crate::features::remote_input::pointer::{self, MouseTarget, PenPoint, TouchIds, TouchPoint};
use crate::media::geometry::video_rect;
type VideoSize = Arc<Mutex<Option<(u32, u32)>>>;
use crate::features::remote_input::{BUTTONS, MouseMode, RemoteInput};
use crate::features::stream_control::StreamControlHandle;

#[derive(Clone)]
pub(super) struct Target {
    hwnd: isize,
    control: StreamControlHandle,
    context: egui::Context,
    track: i32,
    video_size: VideoSize,
    output: [u32; 2],
    top: u32,
    resize_edges: bool,
    raw_since: u64,
}

fn raw_belongs_to_activation(
    message_time: u32,
    activated_at: u64,
    now: u64,
    input_code: usize,
) -> bool {
    // WM_INPUT's code describes the foreground state when the input happened,
    // not when we finally dispatch it. MSG.time uses the wrapping tick clock.
    let age = (now as u32).wrapping_sub(message_time) as i32;
    // Unwrap recent queued input relative to now, not to a potentially weeks-old
    // activation. Clock quantization may put a fresh message just ahead of now.
    input_code & 0xff == 0 && now.saturating_sub(age.max(0) as u64) >= activated_at
}

impl Target {
    pub(super) fn for_window(
        window: &Window,
        control: &StreamControlHandle,
        context: &egui::Context,
        track: i32,
        video_size: &VideoSize,
    ) -> Option<Self> {
        let hwnd = crate::platform::graphics::window_hwnd(window).ok()?;
        let size = window.inner_size();
        Some(Self {
            hwnd: hwnd.0 as isize,
            control: control.clone(),
            context: context.clone(),
            track,
            video_size: video_size.clone(),
            output: [size.width, size.height],
            top: title_bar_height_pixels(window),
            resize_edges: !window.is_maximized() && window.fullscreen().is_none(),
            raw_since: 0,
        })
    }
    fn owner(&self) -> u64 {
        self.hwnd as u64
    }
    fn focused(&self) -> bool {
        unsafe { GetForegroundWindow().0 as isize == self.hwnd }
    }

    fn reverse_drag(&self, point: POINT) -> bool {
        let input = self.control.mouse();
        if input.relative_mode() || !input.owner_holds_left(self.owner()) {
            return false;
        }
        let mut local = point;
        if !unsafe { ScreenToClient(HWND(self.hwnd as _), &mut local).as_bool() } {
            return false;
        }
        if local.x >= 0
            && local.y >= 0
            && local.x < self.output[0] as i32
            && local.y < self.output[1] as i32
        {
            return false;
        }
        if !self.control.drag_drop().available() {
            return false;
        }
        let Some((screen, x, y)) = self.position(point, true) else {
            return false;
        };
        self.control
            .drag_drop()
            .probe(
                self.owner(),
                crate::protocol::drag_drop::Point { screen, x, y },
                input.clone(),
            )
            .is_ok()
    }
    pub(super) fn position(&self, mut point: POINT, dragging: bool) -> Option<pointer::Position> {
        let frame = (*self.video_size.lock().unwrap_or_else(|p| p.into_inner()))?;
        if !unsafe { ScreenToClient(HWND(self.hwnd as _), &mut point).as_bool() } {
            return None;
        }
        let point = [point.x, point.y];
        if !dragging
            && pointer::hits_ui(
                point,
                self.output,
                self.context.pixels_per_point(),
                self.resize_edges,
                |[x, y]| {
                    self.context
                        .layer_id_at(egui::pos2(x, y))
                        .is_some_and(|layer| layer.order != egui::Order::Background)
                },
            )
        {
            return None;
        }
        let rect = video_rect(
            self.control.presentation_size(self.track, frame),
            (self.output[0], self.output[1]),
            self.top,
        );
        pointer::position(rect, point, dragging, || {
            self.control.mouse_screen(self.track)
        })
    }
}

#[derive(Default)]
pub(super) struct RawRouter(
    Mutex<Option<Target>>,
    Mutex<crate::features::remote_input::polling::Monitor>,
    std::sync::atomic::AtomicBool,
    Mutex<TouchIds>,
);

/// `GetMessageExtraInfo` / raw input signature of mouse input Windows makes
/// from touch (bit 0x80 set) and pen (`MI_WP_SIGNATURE`).
const PROMOTED_MASK: usize = 0xFFFF_FF00;
const PROMOTED: usize = 0xFF51_5700;

pub(super) fn router() -> &'static Arc<RawRouter> {
    static ROUTER: OnceLock<Arc<RawRouter>> = OnceLock::new();
    ROUTER.get_or_init(|| Arc::new(RawRouter::default()))
}

impl RawRouter {
    pub(super) fn wake_keyboard(&self, owner: u64) {
        if let Some(target) = self.0.lock().unwrap_or_else(|p| p.into_inner()).as_ref()
            && target.owner() == owner
        {
            // Wake the GUI without locking egui from the input hook thread.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(owner as _)),
                    WM_NULL,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(0),
                )
            };
        }
    }
    pub(super) fn keyboard_allowed(&self, owner: u64) -> bool {
        let Some(target) = self.0.lock().unwrap_or_else(|p| p.into_inner()).clone() else {
            return false;
        };
        if target.owner() != owner || !target.focused() || target.control.drag_drop().interactive()
        {
            return false;
        }
        if target.top == 0 || target.control.mouse().relative_mode() {
            return true;
        }
        let mut point = POINT::default();
        if unsafe { GetCursorPos(&mut point) }.is_err()
            || !unsafe { ScreenToClient(HWND(owner as _), &mut point).as_bool() }
        {
            return false;
        }
        let Some((width, height)) = *target.video_size.lock().unwrap_or_else(|p| p.into_inner())
        else {
            return false;
        };
        let rect = video_rect(
            target
                .control
                .presentation_size(target.track, (width, height)),
            (target.output[0], target.output[1]),
            target.top,
        );
        pointer::in_picture(rect, [point.x, point.y])
    }
    fn wheel(&self, owner: u64, delta: winit::event::MouseScrollDelta) {
        let Some(target) = self.0.lock().unwrap_or_else(|p| p.into_inner()).clone() else {
            return;
        };
        if target.owner() != owner || !target.focused() || target.control.drag_drop().interactive()
        {
            return;
        }
        // Windows winit emits LineDelta from signed WM_MOUSE[H]WHEEL / 120,
        // and reverses horizontal direction. Recover native units, including 1.
        let winit::event::MouseScrollDelta::LineDelta(x, y) = delta else {
            return;
        };
        let Some(units) = pointer::wheel_units(-x, y) else {
            return;
        };
        let input = target.control.mouse();
        if crate::platform::windows::input::system::own_message() && !input.accepts_host_input() {
            return;
        }
        if input.mode() == MouseMode::View || input.waiting_for_neutral() {
            return;
        }
        let mut point = POINT::default();
        if unsafe { GetCursorPos(&mut point) }.is_err() {
            return;
        }
        MouseTarget::resolve(input.relative_mode(), || {
            target.position(point, input.owner_holds_buttons(owner))
        })
        .wheel(input, owner, units);
    }

    fn install(&self, mut target: Target) {
        let previous = {
            let mut slot = self.0.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(previous) = slot.as_ref().filter(|p| {
                p.hwnd == target.hwnd
                    && p.track == target.track
                    && p.control.mouse().same_session(target.control.mouse())
            }) {
                target.raw_since = previous.raw_since;
            } else {
                target.raw_since = unsafe { GetTickCount64() };
                self.2.store(false, std::sync::atomic::Ordering::Relaxed);
            }
            slot.replace(target.clone())
        };
        if let Some(previous) = previous
            && previous.hwnd != target.hwnd
        {
            self.1.lock().unwrap_or_else(|p| p.into_inner()).interrupt();
            previous.control.mouse().pause_owner(previous.owner());
        }
    }

    pub fn clear(&self, owner: u64) {
        let old = {
            let mut target = self.0.lock().unwrap_or_else(|p| p.into_inner());
            if target
                .as_ref()
                .is_some_and(|target| target.owner() == owner)
            {
                target.take()
            } else {
                None
            }
        };
        if let Some(target) = old {
            self.1.lock().unwrap_or_else(|p| p.into_inner()).interrupt();
            target.control.mouse().pause_owner(owner);
        }
    }

    /// Observe but never consume WM_INPUT: winit must still call DefWindowProc
    /// for native input cleanup and maintain its own local UI event behavior.
    pub fn message(&self, pointer: *const std::ffi::c_void) -> bool {
        if pointer.is_null() {
            return false;
        }
        let msg = unsafe { &*pointer.cast::<MSG>() };
        if matches!(
            msg.message,
            WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP | WM_POINTERLEAVE
        ) {
            self.pointer_message(msg);
            return false;
        }
        if msg.message == WM_MOUSEMOVE || host_button_flags(msg).is_some() {
            self.host_message(msg);
            return false;
        }
        if msg.message != WM_INPUT && msg.message != WM_INPUT_DEVICE_CHANGE {
            return false;
        }
        let Some(target) = self.0.lock().unwrap_or_else(|p| p.into_inner()).clone() else {
            return false;
        };
        if target.control.drag_drop().interactive() {
            return false;
        }
        if !target.focused() {
            // A message can observe loss of foreground before winit delivers
            // Focused(false). Retire the native target too, so regaining focus
            // cannot reuse the previous activation's timestamp boundary.
            self.clear(target.owner());
            return false;
        }
        if msg.message == WM_INPUT_DEVICE_CHANGE {
            let mut monitor = self.1.lock().unwrap_or_else(|p| p.into_inner());
            monitor.interrupt();
            monitor.remove(msg.lParam.0 as usize);
            drop(monitor);
            target.control.mouse().pause_owner(target.owner());
            return false;
        }
        if !raw_belongs_to_activation(
            msg.time,
            target.raw_since,
            unsafe { GetTickCount64() },
            msg.wParam.0,
        ) {
            if !self.2.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::debug!(
                    background_input = msg.wParam.0 & 0xff != 0,
                    age_ms = (unsafe { GetTickCount64() } as u32).wrapping_sub(msg.time),
                    "discarded raw mouse report from before input activation"
                );
            }
            // Preserve winit/DefWindowProc cleanup; never route old button edges
            // or pointer movement into the newly active remote-input owner.
            return false;
        }
        let handle = HRAWINPUT(msg.lParam.0 as _);
        let mut header = RAWINPUTHEADER::default();
        let mut header_size = std::mem::size_of::<RAWINPUTHEADER>() as u32;
        let read = unsafe {
            GetRawInputData(
                handle,
                RID_HEADER,
                Some((&mut header as *mut RAWINPUTHEADER).cast()),
                &mut header_size,
                std::mem::size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        if read == u32::MAX || header.dwType != RIM_TYPEMOUSE.0 {
            return false;
        }
        let mut raw = RAWINPUT::default();
        let mut size = std::mem::size_of::<RAWINPUT>() as u32;
        let read = unsafe {
            GetRawInputData(
                handle,
                RID_INPUT,
                Some((&mut raw as *mut RAWINPUT).cast()),
                &mut size,
                std::mem::size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        if read == u32::MAX
            || read
                < (std::mem::size_of::<RAWINPUTHEADER>() + std::mem::size_of::<RAWMOUSE>()) as u32
        {
            target
                .control
                .mouse()
                .pause_for_recovery("读取原始鼠标输入失败");
            return false;
        }
        let mouse = unsafe { raw.data.mouse };
        let host_input = mouse.ulExtraInformation as usize
            == crate::platform::windows::input::system::INPUT_MARKER;
        let input = target.control.mouse();
        // Mouse input Windows makes from touch or pen, while those go as
        // TOUCH / PEN frames.
        let extra = mouse.ulExtraInformation as usize;
        if extra & PROMOTED_MASK == PROMOTED
            && target.control.peer_supports(if extra & 0x80 != 0 {
                crate::protocol::peer::feature::TOUCH
            } else {
                crate::protocol::peer::feature::PEN
            })
        {
            return false;
        }
        if host_input && (!input.accepts_host_input() || !input.relative_mode()) {
            return false;
        }
        // Host-injected button edges have a single owner: the window-message
        // route below. Raw motion remains authoritative in relative mode.
        let flags = if host_input {
            0
        } else {
            unsafe { mouse.Anonymous.Anonymous.usButtonFlags }
        };
        let mode = input.mode();
        if mode == MouseMode::View {
            return false;
        }
        if super::windows_keyboard::observe_mouse_buttons(target.owner(), flags)
            || input.waiting_for_neutral()
        {
            return false;
        }
        let held = input.owner_holds_buttons(target.owner());
        if held && target.reverse_drag(msg.pt) {
            return false;
        }
        let location =
            MouseTarget::resolve(input.relative_mode(), || target.position(msg.pt, held));
        if !host_input
            && location.accepted()
            && mouse.usFlags.0 & 1 == 0
            && (mouse.lLastX != 0 || mouse.lLastY != 0)
        {
            let warning = self.1.lock().unwrap_or_else(|p| p.into_inner()).observe(
                raw.header.hDevice.0 as usize,
                msg.time,
                std::time::Instant::now(),
            );
            if let Some(hz) = warning {
                input.warn_high_polling(hz);
            }
        }
        let delta = (mouse.usFlags.0 & 1 == 0).then_some([mouse.lLastX, mouse.lLastY]);
        location.report(
            input,
            target.owner(),
            delta,
            button_edges(target.owner(), flags),
        );
        // Do not also forward raw wheel flags: WM_MOUSE[H]WHEEL is the sole
        // wheel source.
        false
    }

    /// Touch and pen as TOUCH / PEN frames when the host takes them
    /// (`docs/protocol/touch-pen-brief.md` §3.2). Otherwise Windows' mouse
    /// emulation of touch and pen stays the fallback.
    fn pointer_message(&self, msg: &MSG) {
        use crate::protocol::peer::feature;
        use windows::Win32::UI::Input::Pointer::{
            GetPointerFrameTouchInfo, GetPointerPenInfoHistory, GetPointerType,
        };
        use windows::Win32::UI::WindowsAndMessaging::{POINTER_INPUT_TYPE, PT_PEN, PT_TOUCH};
        let Some(target) = self.0.lock().unwrap_or_else(|p| p.into_inner()).clone() else {
            return;
        };
        let input = target.control.mouse();
        if !target.focused()
            || input.mode() == MouseMode::View
            || input.relative_mode()
            || target.control.drag_drop().interactive()
        {
            return;
        }
        let id = (msg.wParam.0 & 0xffff) as u32;
        let mut kind = POINTER_INPUT_TYPE::default();
        if unsafe { GetPointerType(id, &mut kind) }.is_err() {
            return;
        }
        if kind == PT_TOUCH && target.control.peer_supports(feature::TOUCH) {
            let mut frame = [POINTER_TOUCH_INFO::default(); 10];
            let mut count = frame.len() as u32;
            if unsafe { GetPointerFrameTouchInfo(id, &mut count, Some(frame.as_mut_ptr())) }
                .is_err()
            {
                return;
            }
            let points = frame[..(count as usize).min(frame.len())]
                .iter()
                .filter_map(touch_point);
            let frame = self
                .3
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .frame(points, |point, dragging| target.position(point, dragging));
            if let Some((screen, contacts)) = frame {
                input.touch(target.owner(), screen, contacts);
            }
        } else if kind == PT_PEN && target.control.peer_supports(feature::PEN) {
            let mut history = [POINTER_PEN_INFO::default(); 16];
            let mut count = history.len() as u32;
            if unsafe { GetPointerPenInfoHistory(id, &mut count, Some(history.as_mut_ptr())) }
                .is_err()
            {
                return;
            }
            // Windows provides the most recent sample first.
            let points = history[..(count as usize).min(history.len())]
                .iter()
                .rev()
                .map(|info| pen_point(info, msg.message == WM_POINTERLEAVE));
            if let Some((screen, samples)) = pointer::pen_history(
                points,
                |point, captured| target.position(point, captured),
                || {
                    target
                        .control
                        .mouse_screen(target.track)
                        .map(|(screen, _, _)| screen)
                },
            ) {
                input.pen(target.owner(), screen, samples);
            }
        }
    }

    fn host_message(&self, msg: &MSG) {
        if !crate::platform::windows::input::system::own_message() {
            return;
        }
        let Some(target) = self.0.lock().unwrap_or_else(|p| p.into_inner()).clone() else {
            return;
        };
        let input = target.control.mouse();
        if !target.focused()
            || target.control.drag_drop().interactive()
            || !input.accepts_host_input()
            || !raw_belongs_to_activation(
                msg.time,
                target.raw_since,
                unsafe { GetTickCount64() },
                0,
            )
            || input.mode() == MouseMode::View
        {
            return;
        }
        let flags = host_button_flags(msg).unwrap_or(0);
        if super::windows_keyboard::observe_mouse_buttons(target.owner(), flags)
            || input.waiting_for_neutral()
        {
            return;
        }
        if target.reverse_drag(msg.pt) {
            return;
        }
        let owner = target.owner();
        MouseTarget::resolve(input.relative_mode(), || {
            target.position(msg.pt, input.owner_holds_buttons(owner))
        })
        .report(input, owner, None, button_edges(owner, flags));
    }
}

fn touch_point(info: &POINTER_TOUCH_INFO) -> Option<TouchPoint<POINT>> {
    use crate::protocol::pointer::TouchPhase;
    use windows::Win32::UI::WindowsAndMessaging::{TOUCH_MASK_ORIENTATION, TOUCH_MASK_PRESSURE};
    let flags = info.pointerInfo.pointerFlags;
    let phase = if flags.contains(POINTER_FLAG_CANCELED) {
        TouchPhase::Cancel
    } else if flags.contains(POINTER_FLAG_UP) {
        TouchPhase::Up
    } else if flags.contains(POINTER_FLAG_DOWN) {
        TouchPhase::Down
    } else if flags.contains(POINTER_FLAG_INCONTACT) {
        TouchPhase::Move
    } else {
        return None;
    };
    Some(TouchPoint {
        id: u64::from(info.pointerInfo.pointerId),
        phase,
        point: info.pointerInfo.ptPixelLocation,
        pressure: if info.touchMask & TOUCH_MASK_PRESSURE != 0 {
            info.pressure.min(1024) as f32 / 1024.0
        } else {
            0.0
        },
        orientation: if info.touchMask & TOUCH_MASK_ORIENTATION != 0 {
            info.orientation % 360
        } else {
            0
        },
    })
}

fn pen_point(info: &POINTER_PEN_INFO, leaving: bool) -> PenPoint<POINT> {
    use crate::protocol::pointer::PenPhase;
    use windows::Win32::UI::WindowsAndMessaging::{
        PEN_FLAG_BARREL, PEN_FLAG_ERASER, PEN_FLAG_INVERTED, PEN_MASK_PRESSURE, PEN_MASK_ROTATION,
        PEN_MASK_TILT_X, PEN_MASK_TILT_Y,
    };
    let flags = info.pointerInfo.pointerFlags;
    let contact = flags.contains(POINTER_FLAG_INCONTACT);
    let phase = if flags.contains(POINTER_FLAG_CANCELED) {
        PenPhase::Cancel
    } else if flags.contains(POINTER_FLAG_UP) {
        PenPhase::Up
    } else if flags.contains(POINTER_FLAG_DOWN) {
        PenPhase::Down
    } else if contact {
        PenPhase::Move
    } else if flags.contains(POINTER_FLAG_INRANGE) && !leaving {
        PenPhase::Hover
    } else {
        PenPhase::Leave
    };
    let mask = info.penMask;
    PenPoint {
        phase,
        point: info.pointerInfo.ptPixelLocation,
        contact,
        pressure: (mask & PEN_MASK_PRESSURE != 0)
            .then_some(info.pressure.min(1024) as f32 / 1024.0),
        tilt: [
            if mask & PEN_MASK_TILT_X != 0 {
                info.tiltX
            } else {
                0
            },
            if mask & PEN_MASK_TILT_Y != 0 {
                info.tiltY
            } else {
                0
            },
        ],
        twist: if mask & PEN_MASK_ROTATION != 0 {
            info.rotation
        } else {
            0
        },
        buttons: u32::from(info.penFlags & PEN_FLAG_BARREL != 0)
            | (u32::from(info.penFlags & (PEN_FLAG_INVERTED | PEN_FLAG_ERASER) != 0) << 1),
    }
}

#[cfg(feature = "plugins")]
fn plugin_button(owner: u64, button: u32, down: bool) {
    let key = match button {
        1 => 1,
        2 => 2,
        16 => 4,
        32 => 5,
        64 => 6,
        _ => return,
    };
    crate::plugins::hotkeys::key_event(owner, key, down);
}

fn host_button_flags(msg: &MSG) -> Option<u16> {
    Some(match msg.message {
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => 1,
        WM_LBUTTONUP => 2,
        WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => 4,
        WM_RBUTTONUP => 8,
        WM_MBUTTONDOWN | WM_MBUTTONDBLCLK => 16,
        WM_MBUTTONUP => 32,
        WM_XBUTTONDOWN | WM_XBUTTONDBLCLK | WM_XBUTTONUP => {
            let shift = match (msg.wParam.0 >> 16) & 0xffff {
                1 => 6,
                2 => 8,
                _ => return None,
            };
            (if msg.message == WM_XBUTTONUP { 2 } else { 1 }) << shift
        }
        _ => return None,
    })
}

fn button_edges(_owner: u64, flags: u16) -> impl Iterator<Item = (u32, bool)> {
    let edges = BUTTONS
        .into_iter()
        .enumerate()
        .flat_map(move |(index, button)| {
            let down = flags & (1 << (2 * index)) != 0;
            let up = flags & (2 << (2 * index)) != 0;
            [(button, true, down), (button, false, up)]
                .into_iter()
                .filter(|(_, _, present)| *present)
                .map(|(button, down, _)| (button, down))
        });
    #[cfg(feature = "plugins")]
    let edges = edges.inspect(move |&(button, down)| plugin_button(_owner, button, down));
    edges
}

pub(super) struct WindowMouse {
    drag: crate::features::drag_drop::controller::Controller,
    owner: u64,
    _session_notifications: super::windows_keyboard::SessionNotifications,
    input: RemoteInput,
    grabbed: bool,
    capture_center: Option<POINT>,
    restore_position: Option<winit::dpi::PhysicalPosition<f64>>,
    shape: Option<Arc<crate::features::remote_cursor::CursorImage>>,
    decoded_shape: Option<image::RgbaImage>,
    system_source: Option<super::windows_cursor::SystemCursorSource>,
    system_cursor: Option<super::windows_cursor::SystemCursor>,
    cursor_size: [u32; 2],
    cursor: Cursor,
    using_cursor: bool,
    _repaint: Arc<dyn Fn() + Send + Sync>,
}

impl WindowMouse {
    pub fn new(window: &Window, control: &StreamControlHandle, context: &egui::Context) -> Self {
        let owner = crate::platform::graphics::window_hwnd(window).map_or(0, |hwnd| hwnd.0 as u64);
        // winit registers windows for WM_TOUCH where a digitizer exists; touch
        // must arrive as WM_POINTER to be read with its frame and pressure.
        if owner != 0 {
            let _ = unsafe {
                windows::Win32::UI::Input::Touch::UnregisterTouchWindow(HWND(owner as _))
            };
        }
        let ctx = context.clone();
        Self {
            drag: control.drag_drop().clone(),
            owner,
            _session_notifications: super::windows_keyboard::SessionNotifications::new(
                owner, control,
            ),
            input: control.mouse().clone(),
            grabbed: false,
            capture_center: None,
            restore_position: None,
            shape: None,
            decoded_shape: None,
            system_source: None,
            system_cursor: None,
            cursor_size: [0; 2],
            cursor: CursorIcon::Default.into(),
            using_cursor: false,
            _repaint: control.mouse().subscribe(move || ctx.request_repaint()),
        }
    }

    pub fn release(&mut self, window: &Window) {
        if self.drag.handoff_pending() {
            return;
        }
        super::windows_keyboard::clear(self.owner);
        if let Some(cursor) = &self.system_cursor {
            cursor.set_active(false);
        }
        router().clear(self.owner);
        self.input.pause_owner(self.owner);
        self.release_capture(window);
        if self.using_cursor {
            window.set_cursor_visible(true);
            window.set_cursor(CursorIcon::Default);
            self.using_cursor = false;
        }
    }

    pub fn wheel(&self, delta: winit::event::MouseScrollDelta) {
        router().wheel(self.owner, delta);
    }

    fn release_capture(&mut self, window: &Window) -> bool {
        if self.grabbed {
            if let Err(error) = window.set_cursor_grab(CursorGrabMode::None) {
                self.input
                    .fail((t().viewer.mouse_release_failed)(&error.to_string()));
                return false;
            }
            self.grabbed = false;
            self.capture_center = None;
            window.set_cursor_visible(true);
            if window.has_focus()
                && let Some(position) = self.restore_position.take()
                && let Err(error) = window.set_cursor_position(position)
            {
                self.input
                    .fail((t().viewer.mouse_restore_failed)(&error.to_string()));
                return false;
            }
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub fn refresh(
        &mut self,
        window: &Window,
        context: &egui::Context,
        control: &StreamControlHandle,
        track: i32,
        video_size: &VideoSize,
        intercept_shortcuts: bool,
        attentive: bool,
        event_loop: &ActiveEventLoop,
    ) {
        let mode = self.input.mode();
        let relative = self.input.relative_mode();
        let frame_size = *video_size.lock().unwrap_or_else(|p| p.into_inner());
        if !attentive
            || mode == MouseMode::View
            || control.drag_drop().interactive()
            || frame_size.is_none()
        {
            self.release(window);
            return;
        }
        if !relative {
            let mut remote_position = None;
            if let Some(point) = control.take_mouse_restore_point(track)
                && let Some((width, height)) = frame_size
            {
                let size = window.inner_size();
                let rect = video_rect(
                    control.presentation_size(track, (width, height)),
                    (size.width, size.height),
                    title_bar_height_pixels(window),
                );
                let [x, y] = pointer::restore_position(rect, point);
                remote_position = Some(winit::dpi::PhysicalPosition::new(x, y));
            }
            // Smart cursor transitions change pointer presentation, not the
            // user's held-button state. Explicit pause/exit uses release().
            if remote_position.is_some() {
                self.restore_position = remote_position;
            }
            if !self.release_capture(window) {
                return;
            }
            // Capture was already released while waiting for a capture RPC.
            // Still apply the one-shot remote restore after Smart is confirmed.
            if remote_position.is_some()
                && let Some(position) = self.restore_position.take()
                && let Err(error) = window.set_cursor_position(position)
            {
                self.input
                    .fail((t().viewer.mouse_restore_failed)(&error.to_string()));
                self.release(window);
                return;
            }
        }
        let size = window.inner_size();
        let target = Target {
            hwnd: self.owner as isize,
            control: control.clone(),
            context: context.clone(),
            track,
            video_size: video_size.clone(),
            output: [size.width, size.height],
            top: title_bar_height_pixels(window),
            resize_edges: !window.is_maximized() && window.fullscreen().is_none(),
            raw_since: 0,
        };
        if relative && let Some((width, height)) = frame_size {
            let rect = video_rect(
                control.presentation_size(track, (width, height)),
                (size.width, size.height),
                target.top,
            );
            let local_center = winit::dpi::PhysicalPosition::new(
                (rect.left + rect.right) / 2,
                (rect.top + rect.bottom) / 2,
            );
            let mut center = POINT {
                x: local_center.x,
                y: local_center.y,
            };
            if !unsafe { ClientToScreen(HWND(self.owner as _), &mut center).as_bool() } {
                self.input
                    .fail(t().viewer.mouse_capture_area_unknown.into());
                self.release(window);
                return;
            }
            if !self.grabbed || self.capture_center != Some(center) {
                if !self.grabbed {
                    self.restore_position = None;
                    let mut point = POINT::default();
                    if unsafe { GetCursorPos(&mut point) }.is_ok()
                        && unsafe { ScreenToClient(HWND(self.owner as _), &mut point).as_bool() }
                    {
                        self.restore_position = Some(winit::dpi::PhysicalPosition::new(
                            f64::from(point.x),
                            f64::from(point.y),
                        ));
                    }
                }
                // Winit alone owns clipping. Locked keeps the hidden cursor at
                // this video point; resize/move updates it without releasing keys.
                let result = window
                    .set_cursor_grab(CursorGrabMode::None)
                    .and_then(|()| window.set_cursor_position(local_center))
                    .and_then(|()| window.set_cursor_grab(CursorGrabMode::Locked));
                if let Err(error) = result {
                    self.input
                        .fail((t().viewer.game_mouse_capture_failed)(&error.to_string()));
                    // Also retire a capture whose final native call partly failed.
                    self.grabbed = true;
                    self.release(window);
                    return;
                }
                self.grabbed = true;
                self.capture_center = Some(center);
            }
        }
        let mut point = POINT::default();
        let hovering =
            unsafe { GetCursorPos(&mut point) }.is_ok() && target.position(point, false).is_some();
        if !relative && hovering {
            if let Some(remote) = control.remote_cursor() {
                let changed = self
                    .shape
                    .as_ref()
                    .is_none_or(|shape| !Arc::ptr_eq(shape, &remote.image));
                let scale = match (frame_size, control.mouse_screen(track)) {
                    (Some((width, height)), Some((_, remote_w, remote_h))) => {
                        let rect = video_rect(
                            control.presentation_size(track, (width, height)),
                            (size.width, size.height),
                            target.top,
                        );
                        pointer::cursor_scale(rect, [remote_w, remote_h])
                    }
                    _ => 1.0,
                };
                if changed {
                    self.decoded_shape = decode_cursor(&remote.image).unwrap_or_else(|error| {
                        tracing::warn!(%error, "remote cursor image unavailable");
                        None
                    });
                    self.system_source = if self.decoded_shape.is_none() {
                        super::windows_cursor::SystemCursorSource::load(
                            remote.image.system_type,
                            [remote.image.width, remote.image.height],
                        )
                        .map_err(|error| tracing::warn!(%error, "system cursor source unavailable"))
                        .ok()
                    } else {
                        None
                    };
                }
                let source_size = self
                    .system_source
                    .as_ref()
                    .map_or([remote.image.width, remote.image.height], |source| {
                        source.size
                    });
                let dimensions =
                    pointer::cursor_dimensions(source_size, scale, winit::window::MAX_CURSOR_SIZE);
                if changed || self.cursor_size != dimensions {
                    self.system_cursor = None;
                    self.cursor = make_cursor(
                        &remote.image,
                        self.decoded_shape.as_ref(),
                        dimensions,
                        event_loop,
                    )
                    .unwrap_or_else(|error| {
                        tracing::warn!(%error, "remote native cursor unavailable");
                        system_cursor(remote.image.system_type).into()
                    });
                    if let Some(source) = &self.system_source {
                        self.system_cursor = super::windows_cursor::SystemCursor::new(
                            HWND(self.owner as _),
                            source,
                            dimensions,
                        )
                        .map_err(|error| tracing::warn!(%error, "scaled system cursor unavailable"))
                        .ok();
                    }
                    self.cursor_size = dimensions;
                }
                self.shape = Some(remote.image);
            } else {
                self.shape = None;
                self.decoded_shape = None;
                self.system_cursor = None;
                self.system_source = None;
                self.cursor_size = [0; 2];
                self.cursor = CursorIcon::Default.into();
            }
            window.set_cursor(self.cursor.clone());
            if let Some(cursor) = &self.system_cursor {
                cursor.set_active(true);
            }
            self.using_cursor = true;
        } else if self.using_cursor {
            if let Some(cursor) = &self.system_cursor {
                cursor.set_active(false);
            }
            window.set_cursor(CursorIcon::Default);
            self.using_cursor = false;
        }
        // Controlled mode gets its cursor from the video. Smart-hidden and
        // forced-relative modes also hide the local pointer.
        window.set_cursor_visible(!relative && (!hovering || !control.remote_cursor_hidden()));
        self.using_cursor |= relative;
        router().install(target);
        super::windows_keyboard::set_target(self.owner, &self.input, intercept_shortcuts);
    }
}

impl Drop for WindowMouse {
    fn drop(&mut self) {
        super::windows_keyboard::clear(self.owner);
        router().clear(self.owner);
        self.input.pause_owner(self.owner);
        // Winit releases cursor clipping with the owning Window. Normal paths
        // explicitly call release() while that Window is still alive.
    }
}

fn system_cursor(kind: i32) -> CursorIcon {
    match kind {
        32513 => CursorIcon::Text,
        32514 => CursorIcon::Wait,
        32515 => CursorIcon::Crosshair,
        32642 => CursorIcon::NwseResize,
        32643 => CursorIcon::NeswResize,
        32644 => CursorIcon::EwResize,
        32645 => CursorIcon::NsResize,
        32646 => CursorIcon::Move,
        32648 => CursorIcon::NotAllowed,
        32649 => CursorIcon::Pointer,
        32650 => CursorIcon::Progress,
        32651 => CursorIcon::Help,
        _ => CursorIcon::Default,
    }
}

fn decode_cursor(
    shape: &crate::features::remote_cursor::CursorImage,
) -> anyhow::Result<Option<image::RgbaImage>> {
    if shape.png.is_empty() {
        return Ok(None);
    }
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(&shape.png), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode()?.into_rgba8();
    anyhow::ensure!(
        image.width() == shape.width && image.height() == shape.height,
        "cursor dimensions mismatch"
    );
    Ok(Some(image))
}

fn scaled_cursor_pixels(image: &image::RgbaImage, dimensions: [u32; 2]) -> Vec<u8> {
    if [image.width(), image.height()] == dimensions {
        return image.as_raw().clone();
    }
    // Filter premultiplied colors so transparent PNG borders do not produce
    // dark/colored fringes. Winit expects straight alpha at the API boundary.
    let premultiplied = image::Rgba32FImage::from_fn(image.width(), image.height(), |x, y| {
        let p = image.get_pixel(x, y);
        let a = f32::from(p[3]) / 255.0;
        image::Rgba([
            f32::from(p[0]) / 255.0 * a,
            f32::from(p[1]) / 255.0 * a,
            f32::from(p[2]) / 255.0 * a,
            a,
        ])
    });
    let resized = image::imageops::resize(
        &premultiplied,
        dimensions[0],
        dimensions[1],
        image::imageops::FilterType::Triangle,
    );
    let mut pixels = Vec::with_capacity(resized.len());
    for p in resized.pixels() {
        let alpha = (p[3] * 255.0).round().clamp(0.0, 255.0) as u8;
        for c in &p.0[..3] {
            pixels.push(if alpha == 0 {
                0
            } else {
                (c / p[3] * 255.0).round().clamp(0.0, 255.0) as u8
            });
        }
        pixels.push(alpha);
    }
    pixels
}

fn make_cursor(
    shape: &crate::features::remote_cursor::CursorImage,
    image: Option<&image::RgbaImage>,
    dimensions: [u32; 2],
    event_loop: &ActiveEventLoop,
) -> anyhow::Result<Cursor> {
    let Some(image) = image else {
        return Ok(system_cursor(shape.system_type).into());
    };
    // Use the rounded bitmap dimensions for the hotspot, matching CreateIconIndirect.
    let hotspot = [0, 1].map(|axis| {
        (u64::from(shape.hotspot[axis]) * u64::from(dimensions[axis])
            / u64::from([shape.width, shape.height][axis].max(1)))
        .min(u64::from(dimensions[axis] - 1)) as u16
    });
    let source = CustomCursor::from_rgba(
        scaled_cursor_pixels(image, dimensions),
        dimensions[0].try_into()?,
        dimensions[1].try_into()?,
        hotspot[0],
        hotspot[1],
    )?;
    Ok(event_loop.create_custom_cursor(source).into())
}
