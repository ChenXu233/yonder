//! Foreground keyboard routing. The hook never waits for transport or logs keys.
//! Keys are tracked by virtual key locally and forwarded by the HID usage of
//! their scan code, so the host's layout and IME interpret them.
use crate::i18n::t;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, OnceLock, mpsc};
use std::thread::JoinHandle;

use anyhow::{Context, Result};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW, KBDLLHOOKSTRUCT, MSG,
    PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::features::remote_input::key_route::{
    Edge, KeyRoute, MAX_PENDING_KEYS, Route, WindowAction,
};
use crate::features::remote_input::{MouseMode, RemoteInput};
use crate::platform::windows::input::keyboard;
use farwing_client_core::features::viewer_shortcuts::modifiers;

/// Winit registers mouse AND keyboard raw devices at event-loop creation.
/// This client uses only RAWMOUSE; keyboard uses a hook plus window state events.
/// Remove just the unused keyboard class before showing/focusing a window.
pub(super) fn remove_unused_raw_keyboard() -> Result<()> {
    use windows::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices};
    let keyboard = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: 6,
        dwFlags: RIDEV_REMOVE,
        hwndTarget: HWND::default(),
    };
    unsafe { RegisterRawInputDevices(&[keyboard], std::mem::size_of::<RAWINPUTDEVICE>() as u32) }
        .context(t().viewer.raw_keyboard_remove_failed)?;
    tracing::debug!("unused raw keyboard registration removed; raw mouse retained");
    Ok(())
}

struct Target {
    owner: u64,
    input: RemoteInput,
    generation: u64,
    activation: u64,
    intercept_shortcuts: bool,
}

fn usage(edge: Edge) -> Option<u32> {
    keyboard::observed(u16::from(edge.key), edge.code.unwrap_or_default())
}

struct Router {
    installed: bool,
    shortcut: Option<(u64, super::windows_presenter::ViewerShortcut)>,
    target: Option<Target>,
    keys: KeyRoute,
    /// Viewer windows whose IME is suspended for control, and whether their
    /// default input context must be restored.
    ime: BTreeMap<u64, bool>,
    diagnostic_seen: u64,
    neutral_wait_since: std::time::Instant,
    configuration: u64,
    windows: BTreeMap<u64, crate::features::stream_control::StreamControlHandle>,
}

impl Default for Router {
    fn default() -> Self {
        Self {
            installed: false,
            shortcut: None,
            target: None,
            keys: KeyRoute::new(unsafe { GetTickCount64() } as u32),
            ime: BTreeMap::new(),
            diagnostic_seen: 0,
            neutral_wait_since: std::time::Instant::now(),
            configuration: crate::application::viewer_shortcuts::revision(),
            windows: BTreeMap::new(),
        }
    }
}

fn router() -> MutexGuard<'static, Router> {
    static ROUTER: OnceLock<Mutex<Router>> = OnceLock::new();
    ROUTER
        .get_or_init(|| Mutex::new(Router::default()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

fn with_router<T>(f: impl FnOnce(&mut Router) -> T) -> T {
    f(&mut router())
}

fn blocked_modifiers(keys: &KeyRoute) -> bool {
    [91, 92, 160, 161, 162, 163, 164, 165]
        .into_iter()
        .any(|key| keys.key(key).blocked)
}

fn activation_modifier(key: u16) -> bool {
    matches!(key, 16..=18 | 91..=92 | 160..=165)
}

fn windows_state_key(key: u16) -> bool {
    matches!(key, 16..=18 | 20 | 144..=145 | 160..=165)
}

fn keyboard_key(key: u16) -> bool {
    // Canonical keyboard VKs (left/right modifiers have already been resolved).
    // Do not wait for releases of reserved, gamepad, IME process/packet or
    // intermediate values. Keep international, IME On/Off and OEM keyboard keys.
    matches!(key,
        0x08 | 0x09 | 0x0c | 0x0d | 0x13..=0x19 |
        0x1a..=0x39 | 0x41..=0x5d | 0x5f..=0x87 | 0x90..=0x96 |
        0xa0..=0xb7 | 0xba..=0xc0 | 0xdb..=0xdf | 0xe1..=0xe4 |
        0xe6 | 0xe9..=0xfb | 0xfd..=0xfe)
}

fn intercept_key(key: u8, keys: &KeyRoute, intercept_shortcuts: bool) -> bool {
    // Capture ordinary keys before local RegisterHotKey/IME handling can take
    // them away from the viewer. A list of known system chords misses arbitrary
    // application hotkeys (including single-key bindings such as PrintScreen).
    // Let Ctrl/Shift/Alt and lock keys update Windows state;
    // their window events remain ordered before the intercepted primary key.
    if crate::application::viewer_shortcuts::suspended() || windows_state_key(key.into()) {
        return false;
    }
    let held = |slot| slot == key || keys.key(slot).held();
    let mask = modifiers(
        held(162) || held(163),
        held(160) || held(161),
        held(164) || held(165),
        held(91) || held(92),
    );
    intercept_shortcuts
        || crate::application::viewer_shortcuts::match_key(key.into(), mask).is_some()
}

pub(super) struct SessionNotifications {
    owner: u64,
    registered: bool,
}

impl SessionNotifications {
    pub fn new(owner: u64, control: &crate::features::stream_control::StreamControlHandle) -> Self {
        use windows::Win32::System::RemoteDesktop::{
            NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
        };
        with_router(|r| {
            r.windows.insert(owner, control.clone());
        });
        let registered =
            unsafe { WTSRegisterSessionNotification(HWND(owner as _), NOTIFY_FOR_THIS_SESSION) }
                .map_err(|error| tracing::warn!(%error, "session lock notification unavailable"))
                .is_ok();
        Self { owner, registered }
    }
}

impl Drop for SessionNotifications {
    fn drop(&mut self) {
        if self.registered {
            let _ = unsafe {
                windows::Win32::System::RemoteDesktop::WTSUnRegisterSessionNotification(HWND(
                    self.owner as _,
                ))
            };
        }
        with_router(|r| {
            r.windows.remove(&self.owner);
        });
    }
}

fn normalize_key(key: u32, scan: u32, extended: bool) -> u16 {
    match key {
        16 => {
            if scan == 0x36 {
                161
            } else {
                160
            }
        }
        17 => {
            if extended {
                163
            } else {
                162
            }
        }
        18 => {
            if extended {
                165
            } else {
                164
            }
        }
        _ => key as u16,
    }
}

/// Before TranslateMessage/winit/egui, on the window thread, not a render tick.
pub(super) fn message(pointer: *const std::ffi::c_void) -> bool {
    if pointer.is_null() {
        return false;
    }
    let msg = unsafe { &*pointer.cast::<MSG>() };
    let key_message = matches!(
        msg.message,
        WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP
    );
    with_router(|r| {
        if msg.message == windows::Win32::UI::WindowsAndMessaging::WM_WTSSESSION_CHANGE
            && matches!(msg.wParam.0, 2 | 4 | 6 | 7) // console/remote disconnect, logoff, lock
            && r.windows.contains_key(&(msg.hwnd.0 as u64))
        {
            r.suspend_desktop();
            return false;
        }
        if !key_message {
            r.drain_keys();
            return false;
        }
        if !(8..=254).contains(&msg.wParam.0) || msg.wParam.0 == 231 {
            return false;
        }
        let own = crate::platform::windows::input::system::own_message();
        let flags = msg.lParam.0 as u32;
        let scan = (flags >> 16) & 0xff;
        let code = scan as u16 | if flags & (1 << 24) != 0 { 0xe000 } else { 0 };
        let virtual_key = if msg.wParam.0 == 229 {
            // The local IME may replace wParam with VK_PROCESSKEY. Preserve
            // the original physical key; committed text is not forwarded.
            unsafe { windows::Win32::UI::Input::Ime::ImmGetVirtualKey(msg.hwnd) }
        } else {
            msg.wParam.0 as u32
        };
        if !(8..=254).contains(&virtual_key) || virtual_key == 231 {
            return false;
        }
        let down = matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN);
        let mut key = normalize_key(virtual_key, scan, flags & (1 << 24) != 0);
        if scan == 0 && matches!(virtual_key, 16..=18) {
            // SendInput without a scan code can leave a generic modifier in
            // WM_KEY*. Its associated hook edge still identifies the side.
            let left = 160 + 2 * (virtual_key as u8 - 16);
            if let Some(side) =
                r.keys
                    .pending_side(msg.hwnd.0 as u64, msg.time, down, left, left + 1)
            {
                key = side.into();
            }
        }
        if !keyboard_key(key) {
            return false;
        }
        let count = if down { (flags & 0xffff).max(1) } else { 1 };
        if count > MAX_PENDING_KEYS as u32 {
            r.stop_ordering();
            return true;
        }
        let mut consumed = false;
        for repeat in 0..count {
            consumed |= r.window_edge(
                msg.hwnd.0 as u64,
                Edge {
                    key: key as u8,
                    code: (scan != 0).then_some(code),
                    down,
                    injected: false,
                    time: msg.time,
                    own,
                },
                down && flags & (1 << 30) == 0 && repeat == 0,
                count > 1,
            );
        }
        consumed
    })
}

pub(super) struct KeyboardHook {
    thread: Option<JoinHandle<()>>,
    thread_id: u32,
}

impl KeyboardHook {
    pub fn install() -> Result<Self> {
        let (ready, receive) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("keyboard-input".into())
            .spawn(move || {
                // The installing thread must keep pumping messages. Do not tie
                // LowLevelHooksTimeout to GUI/font/device initialization or drawing.
                let mut message = MSG::default();
                unsafe {
                    let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
                }
                let result = (|| -> Result<_> {
                    let module = unsafe { GetModuleHandleW(None) }
                        .context(t().viewer.keyboard_module_failed)?;
                    unsafe {
                        SetWindowsHookExW(
                            WH_KEYBOARD_LL,
                            Some(keyboard_proc),
                            Some(HINSTANCE(module.0)),
                            0,
                        )
                    }
                    .context(t().viewer.keyboard_hook_failed)
                })();
                let hook = match result {
                    Ok(hook) => hook,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                router().installed = true;
                tracing::debug!("keyboard hook installed on dedicated message pump");
                let thread_id = unsafe { GetCurrentThreadId() };
                if ready.send(Ok(thread_id)).is_ok() {
                    loop {
                        let result = unsafe { GetMessageW(&mut message, None, 0, 0) }.0;
                        if result <= 0 {
                            break;
                        }
                        unsafe {
                            let _ = TranslateMessage(&message);
                            DispatchMessageW(&message);
                        }
                    }
                }
                let _ = unsafe { UnhookWindowsHookEx(hook) };
                let mut r = router();
                r.clear();
                r.installed = false;
            })
            .context(t().viewer.keyboard_thread_create_failed)?;
        match receive
            .recv()
            .context(t().viewer.keyboard_thread_start_failed)
            .and_then(|result| result)
        {
            Ok(thread_id) => Ok(Self {
                thread: Some(thread),
                thread_id,
            }),
            Err(error) => {
                let _ = thread.join();
                Err(error)
            }
        }
    }
}

impl Drop for KeyboardHook {
    fn drop(&mut self) {
        {
            let mut r = router();
            r.clear();
            r.installed = false;
        }
        if let Some(thread) = self.thread.take() {
            if unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok()
                || thread.is_finished()
            {
                let _ = thread.join();
            } else {
                tracing::warn!("could not stop keyboard message pump; routing is disabled");
            }
        }
    }
}

impl Router {
    fn snapshot_keys(&mut self, mut down: impl FnMut(u16) -> bool) -> (usize, usize) {
        let mut ignored = 0;
        let mut intercepted = 0;
        for i in 8..255 {
            let canonical = keyboard_key(i as u16);
            let sampled = down(i as u16);
            ignored += usize::from(sampled && !canonical);
            // An intercepted DOWN may never enter Windows' async state. Its
            // live hook route, not a stale local-consumption obligation, owns it.
            let hook_held = self
                .keys
                .key_mut(i)
                .sample(canonical && sampled, activation_modifier(i.into()));
            intercepted += usize::from(hook_held);
        }
        for i in [1, 2, 4, 5, 6] {
            self.keys.key_mut(i).button(down(i.into()), true);
        }
        let isolated = self.keys.isolated_count();
        if isolated != 0 {
            tracing::debug!(
                isolated_keys = isolated,
                "inherited hook keys quarantined separately from activation"
            );
        }
        (ignored, intercepted)
    }

    fn reconcile_sampled_keys(&mut self, down: impl FnMut(u8) -> bool) {
        // Called on the foreground GUI thread, never from the low-level hook
        // (whose callback precedes the async-state update). Do not overtake
        // ordered key edges, synthesize input, or clear a hook-owned hold.
        if !self
            .target
            .as_ref()
            .is_some_and(|t| t.input.waiting_for_neutral())
        {
            return;
        }
        let Some(released) = self.keys.reconcile(down) else {
            return;
        };
        if released != 0 {
            tracing::debug!(
                released_count = released,
                "activation input snapshot releases reconciled"
            );
        }
        self.finish_neutral();
    }

    /// Return whether this edge belonged to the blocked activation, including
    /// the final UP. Only a later edge may be sent after both devices are neutral.
    fn finish_neutral(&self) -> bool {
        let Some(target) = &self.target else {
            return false;
        };
        if !target.input.waiting_for_neutral() {
            return false;
        }
        if self.keys.neutral() {
            target.input.confirm_neutral(target.activation);
            if !target.input.waiting_for_neutral() {
                tracing::info!(
                    elapsed_ms = self.neutral_wait_since.elapsed().as_millis() as u64,
                    "keyboard and mouse activation wait cleared"
                );
            }
        }
        true
    }

    fn suspend_desktop(&mut self) {
        // This is a control revocation, not a synthetic remote lock command.
        // Release obligations already handed to transport remain in its queue.
        for control in self.windows.values() {
            let state = control.snapshot();
            if state.mouse_mode != MouseMode::View || state.mouse_pending {
                let _ = control.suspend_mouse_control();
            }
            control.mouse().reconcile_keyboard_releases();
        }
        self.clear();
        self.keys = KeyRoute::new(unsafe { GetTickCount64() } as u32);
        tracing::debug!("local desktop transition revoked remote input");
    }
    // One observation per stage/source/activation. No per-event keys or text.
    fn diagnostic(&mut self, stage: u8, injected: bool, reason: &'static str) {
        if self.target.is_none() {
            return;
        }
        let bit = 1u64 << (stage * 2 + u8::from(injected));
        if self.diagnostic_seen & bit == 0 {
            self.diagnostic_seen |= bit;
            tracing::debug!(injected, reason, "keyboard routing observation");
        }
    }
    fn clear(&mut self) {
        self.keys.deactivate(unsafe { GetTickCount64() } as u32);
        self.shortcut = None;
        if let Some(target) = self.target.take() {
            target.input.pause_owner(target.owner);
        }
    }

    fn stop_ordering(&mut self) {
        if let Some(target) = &self.target {
            target.input.pause_for_recovery("键盘事件顺序中断");
        }
        self.clear();
    }

    fn drain_keys(&mut self) {
        if self
            .target
            .as_ref()
            .is_some_and(|t| t.activation != t.input.activation_generation())
        {
            // Transport/UI reactivation can precede set_target on the next
            // frame. Queued edges still belong to the previous acquisition.
            self.clear();
            return;
        }
        while let Some((route, edge)) = self.keys.pop_ready() {
            if route == Route::Local {
                #[cfg(feature = "plugins")]
                crate::plugins::hotkeys::key_event(0, edge.key.into(), edge.down);
                let key = self.keys.key_mut(edge.key);
                key.dispatch(edge.down);
                key.blocked = edge.down;
                self.finish_neutral();
            } else {
                self.event(edge);
            }
        }
    }

    fn observe_hook(&mut self, edge: Edge) -> bool {
        if self.filter_own_input(edge) {
            return false;
        }
        let (route, same_scope) = self.keys.observe(edge, |keys| {
            let Some(target) = self.target.as_ref().filter(|t| {
                self.installed
                    && unsafe { GetForegroundWindow() } == HWND(t.owner as _)
                    && t.input.mode() != MouseMode::View
                    && super::windows_mouse::router().keyboard_allowed(t.owner)
            }) else {
                return Route::Local;
            };
            if target.input.keyboard_supported()
                && intercept_key(edge.key, keys, target.intercept_shortcuts)
            {
                Route::Captured(target.owner)
            } else {
                Route::Window(target.owner)
            }
        });
        if same_scope
            && let Some(target) = self.target.as_ref().filter(|target| match route {
                Route::Local => unsafe { GetForegroundWindow() == HWND(target.owner as _) },
                Route::Window(owner) | Route::Captured(owner) => target.owner == owner,
            })
        {
            if !self.keys.enqueue(edge, route, target.owner) {
                self.stop_ordering();
            }
            if let Route::Captured(owner) = route {
                super::windows_mouse::router().wake_keyboard(owner);
            }
        } else if !edge.down {
            // A release still retires the old press after the owner lost focus.
            self.keys.key_mut(edge.key).retire();
            self.finish_neutral();
        }
        matches!(route, Route::Captured(_))
    }

    fn window_edge(&mut self, owner: u64, edge: Edge, fresh: bool, coalesced: bool) -> bool {
        if self.filter_own_input(edge) {
            return false;
        }
        let active = self.target.as_ref().is_some_and(|t| t.owner == owner);
        let (action, mut owned) = self.keys.window(owner, edge, coalesced, active, |key| {
            windows_state_key(key.into())
        });
        match action {
            WindowAction::Stale => return owned,
            WindowAction::Interrupt => self.stop_ordering(),
            WindowAction::Drain => self.drain_keys(),
            WindowAction::Release => owned |= self.keys.release_window(owner, edge),
            WindowAction::Ignore => {}
            WindowAction::Dispatch => {
                self.drain_keys();
                if !edge.down {
                    owned |= self.keys.release_window(owner, edge);
                }
                let scope = self.keys.scope();
                if fresh {
                    // WM_KEYDOWN bit 30 proves this is a new press, not an inherited repeat.
                    if let Some(target) = &self.target
                        && let Some(usage) = usage(edge)
                    {
                        target.input.key(owner, usage, false);
                    }
                    self.keys.key_mut(edge.key).retire();
                }
                owned |= self.event(edge);
                let route = if edge.down
                    && self.target.as_ref().is_some_and(|t| {
                        usage(edge).is_some_and(|usage| t.input.owner_holds_key(owner, usage))
                            || self.keys.key(edge.key).consumed
                    }) {
                    Route::Window(owner)
                } else {
                    Route::Local
                };
                self.keys.record_window(edge, route, scope);
            }
        }
        self.keys.finish_window(edge);
        owned && !windows_state_key(edge.key.into())
    }

    fn filter_own_input(&mut self, edge: Edge) -> bool {
        if !edge.own
            || self
                .target
                .as_ref()
                .is_some_and(|t| t.input.accepts_host_input())
        {
            return false;
        }
        if let Some(current) = self.keys.release_own(edge) {
            // A press previously accepted for this owner still needs its release.
            if current
                && let Some(target) = &self.target
                && let Some(usage) = usage(edge)
            {
                target.input.key(target.owner, usage, false);
            }
            self.finish_neutral();
        }
        true
    }

    fn modifiers(&self) -> u8 {
        let held = |slot| self.keys.key(slot).down();
        modifiers(
            held(17) || held(162) || held(163),
            held(16) || held(160) || held(161),
            held(18) || held(164) || held(165),
            held(91) || held(92),
        )
    }

    fn event(&mut self, edge: Edge) -> bool {
        let Edge {
            key,
            down,
            injected,
            ..
        } = edge;
        let vk = u16::from(key);
        self.diagnostic(0, injected, "window_dispatch_received");
        let prior = self.keys.key_mut(key).dispatch(down);
        if prior.isolated {
            // Repeats inherited from the previous owner must not execute a
            // newly bound local shortcut/plugin either. UP only ends quarantine.
            self.keys.key_mut(key).blocked = down;
            self.finish_neutral();
            return prior.consumed;
        }
        let Some(target) = &mut self.target else {
            if !down {
                self.keys.key_mut(key).blocked = false;
            }
            return prior.consumed;
        };
        if unsafe { GetForegroundWindow() } != HWND(target.owner as _)
            || target.input.mode() == MouseMode::View
        {
            self.diagnostic(2, injected, "inactive_owner");
            self.clear();
            if !down {
                self.keys.key_mut(key).blocked = false;
            }
            return prior.consumed;
        }
        let configuration = crate::application::viewer_shortcuts::revision();
        if configuration != self.configuration || crate::application::viewer_shortcuts::suspended()
        {
            self.configuration = configuration;
            target.input.pause_owner(target.owner);
            target.generation = target.input.keyboard_generation();
            self.keys.change_generation(key, &prior);
            if crate::application::viewer_shortcuts::suspended() {
                self.keys.key_mut(key).blocked = down;
                return prior.consumed;
            }
        }
        let generation = target.input.keyboard_generation();
        if generation != target.generation {
            target.generation = generation;
            self.keys.change_generation(key, &prior);
        }
        if let Some(action) = crate::application::viewer_shortcuts::match_key(vk, self.modifiers())
        {
            // Forwarded keys are swallowed; use native modifier state rather
            // than reconstructing the chord from winit's partial key stream.
            if down {
                if let Some(t) = &mut self.target {
                    t.input.pause_owner(t.owner);
                    t.generation = t.input.keyboard_generation();
                    if !prior.was_down {
                        self.shortcut = Some((t.owner, action));
                        super::windows_mouse::router().wake_keyboard(t.owner);
                    }
                }
                self.keys.block_held();
                self.keys.key_mut(key).consumed = true;
            } else {
                self.keys.key_mut(key).blocked = false;
            }
            return true;
        }
        #[cfg(feature = "plugins")]
        if let Some(target) = &self.target {
            if crate::plugins::hotkeys::key_event(target.owner, vk, down) {
                self.keys.key_mut(key).consumed = down;
                return true;
            }
        }
        if self.finish_neutral() {
            self.keys.key_mut(key).blocked = down;
            self.diagnostic(8, injected, "waiting_for_keyboard_mouse_neutral");
            return prior.consumed;
        }
        if self.keys.key(key).blocked {
            self.diagnostic(3, injected, "quarantined_key");
            if !down {
                self.keys.key_mut(key).blocked = false;
            }
            return prior.consumed;
        }
        let target = self.target.as_mut().expect("checked target");
        let allowed = super::windows_mouse::router().keyboard_allowed(target.owner);
        if down && (!allowed || blocked_modifiers(&self.keys)) {
            self.diagnostic(
                if allowed { 4 } else { 5 },
                injected,
                if allowed {
                    "quarantined_modifier"
                } else {
                    "outside_input_area"
                },
            );
            self.keys.key_mut(key).blocked = true;
            return prior.consumed;
        }
        let Some(usage) = usage(edge) else {
            // No physical key (e.g. a hardware fake Shift): nothing to forward.
            self.diagnostic(9, injected, "no_physical_key");
            return prior.consumed;
        };
        let target = self.target.as_mut().expect("checked target");
        let accepted = target.input.key(target.owner, usage, down);
        target.generation = target.input.keyboard_generation();
        self.diagnostic(
            if accepted { 6 } else { 7 },
            injected,
            if accepted { "queued" } else { "queue_rejected" },
        );
        // Let Windows maintain modifier/lock state, including AltGr's injected
        // Ctrl. Ordinary accepted input must not also reach egui/local IME.
        let consume = accepted && !windows_state_key(vk);
        if down && consume {
            self.keys.key_mut(key).consumed = true;
        }
        consume || prior.consumed
    }
}

pub(super) fn set_target(owner: u64, input: &RemoteInput, intercept_shortcuts: bool) {
    with_router(|r| {
        r.suspend_ime(owner);
        let activation = input.activation_generation();
        if r.target.as_ref().is_some_and(|t| {
            t.owner == owner
                && t.activation == activation
                && t.input.same_session(input)
                && t.intercept_shortcuts == intercept_shortcuts
        }) {
            if unsafe { GetForegroundWindow() } == HWND(owner as _) {
                r.reconcile_sampled_keys(|key| unsafe { GetAsyncKeyState(i32::from(key)) } < 0);
            }
            return;
        }
        r.clear();
        r.diagnostic_seen = 0;
        r.neutral_wait_since = std::time::Instant::now();
        // Keys held before activation belong to the previous local surface.
        let (ignored_snapshot_states, intercepted_keys) =
            r.snapshot_keys(|key| unsafe { GetAsyncKeyState(i32::from(key)) } < 0);
        tracing::debug!(
            quarantined_keys = (8..255).filter(|i| r.keys.key(*i).blocked).count(),
            held_modifiers = blocked_modifiers(&r.keys),
            ignored_snapshot_states,
            intercepted_keys,
            held_mouse_buttons = [1, 2, 4, 5, 6]
                .into_iter()
                .filter(|i| r.keys.key(*i).down())
                .count(),
            "keyboard input owner activated"
        );
        r.target = Some(Target {
            owner,
            input: input.clone(),
            generation: input.keyboard_generation(),
            activation,
            intercept_shortcuts,
        });
        r.finish_neutral();
    });
}

pub(super) fn observe_mouse_buttons(owner: u64, flags: u16) -> bool {
    with_router(|r| {
        if r.target.as_ref().is_none_or(|t| t.owner != owner) {
            return false;
        }
        for (index, key) in [1, 2, 4, 5, 6].into_iter().enumerate() {
            if flags & (1 << (2 * index)) != 0 {
                r.keys.key_mut(key).button(true, false);
            }
            if flags & (2 << (2 * index)) != 0 {
                r.keys.key_mut(key).button(false, false);
            }
        }
        r.finish_neutral()
    })
}

pub(super) fn clear(owner: u64) {
    with_router(|r| {
        r.restore_ime(owner);
        if r.target.as_ref().is_some_and(|t| t.owner == owner) {
            tracing::debug!("keyboard input owner deactivated by GUI");
            r.clear();
        }
    });
}

/// IME association is per window and only its own thread may change it.
fn window_thread(owner: u64) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    unsafe { GetWindowThreadProcessId(HWND(owner as _), None) == GetCurrentThreadId() }
}

impl Router {
    /// Keys go raw to the host, whose IME composes; the viewer's own IME must
    /// not compose while it has control. Called on the window's thread.
    fn suspend_ime(&mut self, owner: u64) {
        use windows::Win32::UI::Input::Ime::{
            ImmAssociateContextEx, ImmGetContext, ImmReleaseContext,
        };
        if self.ime.contains_key(&owner) || !window_thread(owner) {
            return;
        }
        let hwnd = HWND(owner as _);
        let associated = unsafe {
            let context = ImmGetContext(hwnd);
            let associated = !context.is_invalid();
            if associated {
                let _ = ImmReleaseContext(hwnd, context);
            }
            associated
        };
        // Without a context (egui has no text focus) the IME is already off.
        let restore =
            associated && unsafe { ImmAssociateContextEx(hwnd, Default::default(), 0) }.as_bool();
        if restore {
            tracing::debug!("viewer IME suspended for keyboard control");
        }
        self.ime.insert(owner, restore);
    }

    fn restore_ime(&mut self, owner: u64) {
        use windows::Win32::UI::Input::Ime::{IACE_DEFAULT, ImmAssociateContextEx};
        if !self.ime.get(&owner).is_some_and(|_| window_thread(owner)) {
            return;
        }
        if self.ime.remove(&owner) == Some(true) {
            let _ = unsafe {
                ImmAssociateContextEx(HWND(owner as _), Default::default(), IACE_DEFAULT)
            };
            tracing::debug!("viewer IME restored");
        }
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 && data.0 != 0 {
        let down = matches!(message.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        if down || matches!(message.0 as u32, WM_KEYUP | WM_SYSKEYUP) {
            let event = unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) };
            let vk = u32::from(normalize_key(
                event.vkCode,
                event.scanCode,
                event.flags.0 & 1 != 0,
            ));
            // Zero for input injected without a scan code; resolved from the
            // virtual key when forwarded.
            let scan = (event.scanCode & 0xff) as u16
                | if event.flags.0 & 1 != 0 && event.scanCode & 0xff != 0 {
                    0xe000
                } else {
                    0
                };
            if keyboard_key(vk as u16)
                && with_router(|r| {
                    r.observe_hook(Edge {
                        key: vk as u8,
                        code: (scan != 0).then_some(scan),
                        down,
                        injected: event.flags.0 & 0x10 != 0,
                        time: event.time,
                        own: event.dwExtraInfo
                            == crate::platform::windows::input::system::INPUT_MARKER,
                    })
                })
            {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, message, data) }
}

pub(super) fn take_shortcut(owner: u64) -> Option<super::windows_presenter::ViewerShortcut> {
    with_router(|r| {
        if r.shortcut.is_some_and(|(id, _)| id == owner) {
            r.shortcut.take().map(|(_, command)| command)
        } else {
            None
        }
    })
}

/// Called by the foreground window's UI thread after native message dispatch.
/// Toggle state belongs to that thread's input queue; the dedicated hook
/// thread must not sample its own GetKeyState table. Forwarded lock keys
/// toggle both machines; any other local change is sent as `LockState`.
pub(super) fn finish_lock_releases(owner: u64) {
    with_router(|r| {
        if unsafe { GetForegroundWindow() } != HWND(owner as _)
            // A lock key still being dispatched has not reached the model yet.
            || r.keys.pending().any(|edge| matches!(edge.key, 20 | 144 | 145))
        {
            return;
        }
        if let Some(target) = &r.target
            && target.owner == owner
        {
            let local = [20, 144, 145].map(|key| unsafe { GetKeyState(key) } & 1 != 0);
            target.input.sync_locks(owner, local);
        }
    });
}
