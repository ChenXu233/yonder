//! Windows desktop switching and native injection for the shared input state.
use super::{
    Geometry,
    pointers::Devices,
    wire::{Command, Event},
};
use crate::i18n::t;
use crate::platform::windows::input::{hid, keyboard, pointer, system};
use anyhow::{Result, ensure};
use farwing_client_core::features::host::input::engine::{Injector, State};
use std::time::{Duration, Instant};
use windows::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*};

#[derive(Clone, Copy)]
enum KeyRoute {
    Hid(u8),
    Consumer(u8),
}
#[derive(Clone, Copy, PartialEq)]
enum MouseRoute {
    System,
    Hid,
}
#[derive(Clone, Copy)]
enum MouseMode {
    Relative,
    Absolute,
}

pub(crate) struct Engine {
    state: State<Windows, Devices>,
    desktop: system::Desktop,
}

struct Windows {
    device: Option<hid::Device>,
    mouse_route: Option<MouseRoute>,
    mouse_mode: MouseMode,
    sas: bool,
    hardware: bool,
    probe_at: Instant,
    probes: u8,
    origin: u32,
    hid_failed: bool,
    route_diagnostics: u16,
    privileged: bool,
}
impl Engine {
    pub fn new(hardware: bool, origin: u32, privileged: bool) -> Result<Self> {
        let now = Instant::now();
        Ok(Self {
            state: State::new(
                Windows {
                    device: None,
                    mouse_route: None,
                    mouse_mode: MouseMode::Absolute,
                    sas: false,
                    hardware,
                    probe_at: now,
                    probes: 0,
                    origin,
                    hid_failed: false,
                    route_diagnostics: 0,
                    privileged,
                },
                Devices::default(),
            ),
            desktop: system::Desktop::new()?,
        })
    }
    pub fn backend(&self) -> &'static str {
        if self.state.native.device.is_some() {
            "Farwing HID"
        } else if self.state.native.privileged {
            t().features.input_backend_service
        } else {
            t().features.input_backend_user
        }
    }
    pub fn take_sas(&mut self) -> bool {
        std::mem::take(&mut self.state.native.sas)
    }
    pub fn hold_timeout(&mut self, timeout: Duration) {
        self.state.hold_timeout(timeout);
    }
    pub fn synchronize(&mut self, geometry: Geometry) -> Result<()> {
        self.state.synchronize(geometry)?;
        if let Some((desktop, name)) = self.desktop.changed()? {
            let release = self.release();
            // Synthetic devices are rebuilt on the new desktop when used.
            self.state.close_pointers();
            self.desktop.switch(desktop, name)?;
            if release.is_err() {
                self.release()?;
            }
            // HID stays off on secure desktops. The service's native path owns
            // those desktops; switching occurs only after old holds are released.
            self.state.native.device.take();
            self.state.native.probes = 0;
            self.state.native.probe_at = Instant::now();
        }
        let idle = self.state.idle();
        let native = &mut self.state.native;
        if native.hardware
            && self.desktop.ordinary()
            && native.device.is_none()
            && native.probes < 5
            && Instant::now() >= native.probe_at
            && idle
        {
            native.probes += 1;
            native.probe_at = Instant::now() + Duration::from_secs(1u64 << (native.probes - 1));
            match hid::Device::open() {
                Ok(device) => native.device = device,
                Err(error) => {
                    tracing::warn!(%error,"host HID preparation failed; system input retained")
                }
            }
        }
        // Every input request passes here, including absolute/system mouse
        // events and remote heartbeats. A busy broker may never become idle or
        // receive Request::Alive; HID ownership must not depend on either.
        if let Some(device) = &mut native.device
            && let Err(error) = device.tick()
        {
            tracing::warn!(%error,"host HID lease ended; releasing old input state");
            self.state.recover()?;
        }
        Ok(())
    }

    pub fn apply(
        &mut self,
        event: Event,
        geometry: Geometry,
        permitted: impl Fn() -> bool,
    ) -> Result<()> {
        let result = self.apply_inner(event, geometry, &permitted);
        if self.state.native.hid_failed {
            self.state.recover()?;
        }
        result
    }
    fn apply_inner(
        &mut self,
        event: Event,
        geometry: Geometry,
        permitted: &impl Fn() -> bool,
    ) -> Result<()> {
        ensure!(permitted(), "{}", t().features.input_permission_revoked);
        self.synchronize(geometry)?;
        self.state.apply(event, permitted)
    }
    pub fn tick(&mut self) -> Result<()> {
        self.synchronize(self.state.geometry().clone())?;
        self.state.tick()
    }
    pub fn release(&mut self) -> Result<()> {
        self.state.release()
    }
}
impl Windows {
    fn hid_allowed(&self) -> bool {
        // Input aimed back at its originating UI uses marked system events, so
        // it cannot be captured and retransmitted by the same viewer indefinitely.
        let mut foreground = 0;
        unsafe {
            GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut foreground));
        }
        self.device.is_some() && foreground != self.origin
    }
    /// Host shortcuts by virtual key, independent of the host's layout.
    fn shortcut(keys: &[u16], permitted: &impl Fn() -> bool) -> Result<()> {
        let mut pressed = 0;
        let result = keys.iter().try_for_each(|&key| {
            ensure!(permitted(), "{}", t().features.input_shortcut_revoked);
            system::virtual_key(key, true)?;
            pressed += 1;
            Ok(())
        });
        // Release whatever was pressed, in reverse order, even after a failure.
        for &key in keys[..pressed].iter().rev() {
            system::virtual_key(key, false)?;
        }
        result
    }
    fn mouse_report(
        &mut self,
        buttons: u8,
        x: i16,
        y: i16,
        wheel: i16,
        horizontal: i16,
    ) -> Result<()> {
        let mut r = vec![5, buttons];
        for n in [x, y, wheel, horizontal] {
            r.extend(n.to_le_bytes());
        }
        self.hid_report(&r)
    }
    fn hid_report(&mut self, report: &[u8]) -> Result<()> {
        let result = self
            .device
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("{}", t().features.input_hid_gone))?
            .report(report);
        self.hid_failed |= result.is_err();
        result
    }
    fn mouse_route(&self) -> MouseRoute {
        self.mouse_route.unwrap_or(
            // Coordinates and injection backend are independent. Prefer the
            // same owned HID path as physical keys for mouse buttons, including
            // absolute-position control. The wire simulation hint selects an
            // injector implementation; it is not a local HID permission.
            // Preserve system fallback and origin-loop prevention, and retain
            // the down's route until every mouse button has been released.
            if self.hid_allowed() {
                MouseRoute::Hid
            } else {
                MouseRoute::System
            },
        )
    }
}

impl Injector for Windows {
    type ReportKey = KeyRoute;
    fn report_key(&self, usage: u32) -> Option<KeyRoute> {
        if !self.hid_allowed() {
            return None;
        }
        hid::consumer(usage)
            .map(KeyRoute::Consumer)
            .or_else(|| hid::keyboard(usage).map(KeyRoute::Hid))
    }
    fn keyboard_report(
        &mut self,
        changed: KeyRoute,
        pressed: impl Iterator<Item = KeyRoute>,
    ) -> Result<()> {
        if matches!(changed, KeyRoute::Consumer(_)) {
            let mut report = [6, 0];
            for key in pressed {
                if let KeyRoute::Consumer(bit) = key {
                    report[1] |= 1 << bit;
                }
            }
            self.hid_report(&report)?;
            return Ok(());
        }
        let mut report = [0u8; 33];
        report[0] = 1;
        for key in pressed {
            if let KeyRoute::Hid(usage) = key {
                report[1 + usize::from(usage) / 8] |= 1 << (usage % 8);
            }
        }
        self.hid_report(&report)?;
        Ok(())
    }
    fn key(&mut self, usage: u32, down: bool) -> Result<()> {
        let scan = keyboard::scan(usage)
            .ok_or_else(|| anyhow::anyhow!("{}", t().features.input_key_invalid))?;
        system::key(scan, down)
    }
    fn locks(&self) -> [bool; 3] {
        system::locks()
    }
    fn button(&mut self, button: u8, down: bool, buttons: u8, keys_held: bool) -> Result<()> {
        let route = self.mouse_route();
        if down {
            // Record each route/coordinate/keyboard combination only once per
            // session. No key codes, text or foreground application names.
            let signature = u32::from(route == MouseRoute::Hid)
                | (u32::from(matches!(self.mouse_mode, MouseMode::Relative)) << 1)
                | (u32::from(keys_held) << 2)
                | (u32::from(button == 1) << 3);
            let bit = 1u16 << signature;
            if self.route_diagnostics & bit == 0 {
                self.route_diagnostics |= bit;
                tracing::debug!(
                    hid = route == MouseRoute::Hid,
                    relative = matches!(self.mouse_mode, MouseMode::Relative),
                    keyboard_held = keys_held,
                    primary = button == 1,
                    "host mouse button injection route"
                );
            }
        }
        match route {
            MouseRoute::System => system::button(button, down)?,
            MouseRoute::Hid => self.mouse_report(buttons, 0, 0, 0, 0)?,
        }
        self.mouse_route = if buttons == 0 { None } else { Some(route) };
        Ok(())
    }

    fn relative(
        &mut self,
        mut x: i32,
        mut y: i32,
        buttons: u8,
        permitted: &impl Fn() -> bool,
    ) -> Result<()> {
        if buttons == 0 {
            self.mouse_mode = MouseMode::Relative;
        }
        // A drag stays on the collection that accepted its initial button down.
        if self.mouse_route() == MouseRoute::System
            || matches!(self.mouse_mode, MouseMode::Absolute)
        {
            return system::mouse(x, y, 0, MOUSEEVENTF_MOVE);
        }
        while x != 0 || y != 0 {
            ensure!(permitted(), "{}", t().features.input_cancelled);
            let dx = x.clamp(-32767, 32767) as i16;
            let dy = y.clamp(-32767, 32767) as i16;
            self.mouse_report(buttons, dx, dy, 0, 0)?;
            x -= i32::from(dx);
            y -= i32::from(dy);
        }
        Ok(())
    }
    fn absolute(&mut self, (px, py): (i32, i32), buttons: u8) -> Result<()> {
        let (left, top, w, h) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        ensure!(
            w > 1 && h > 1,
            "{}",
            t().features.input_desktop_bounds_invalid
        );
        system::mouse(
            ((f64::from(px) - left as f64) * 65535.0 / (w - 1) as f64).round() as i32,
            ((f64::from(py) - top as f64) * 65535.0 / (h - 1) as f64).round() as i32,
            0,
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        )?;
        if buttons == 0 {
            self.mouse_mode = MouseMode::Absolute;
        }
        Ok(())
    }
    fn wheel(&mut self, x: i32, y: i32, buttons: u8) -> Result<()> {
        // HID wheel units are detents. Preserve fine wheel input through
        // the system path; never round a touchpad increment into a notch.
        let detents = |delta: i32| {
            (delta % 120 == 0)
                .then(|| i16::try_from(delta / 120).ok())
                .flatten()
        };
        if self.mouse_route() == MouseRoute::Hid
            && matches!(self.mouse_mode, MouseMode::Relative)
            && let (Some(vertical), Some(horizontal)) = (detents(y), detents(x))
        {
            if x != 0 || y != 0 {
                self.mouse_report(buttons, 0, 0, vertical, horizontal)?;
            }
        } else {
            if y != 0 {
                system::mouse(0, 0, y as u32, MOUSEEVENTF_WHEEL)?;
            }
            if x != 0 {
                system::mouse(0, 0, x as u32, MOUSEEVENTF_HWHEEL)?;
            }
        }
        Ok(())
    }
    fn command(
        &mut self,
        command: Command,
        keys_clear: bool,
        permitted: &impl Fn() -> bool,
    ) -> Result<()> {
        match command {
            // The virtual keyboard this engine holds (ordinary
            // desktops) sends it when Windows doesn't let the
            // service; otherwise the service does, after this request.
            Command::SecureAttention => match &mut self.device {
                Some(device)
                    if keys_clear
                        && !crate::platform::windows::host_service::service::sas_policy() =>
                {
                    hid::ctrl_alt_del(device)?
                }
                _ => self.sas = true,
            },
            Command::Lock => unsafe {
                windows::Win32::System::Shutdown::LockWorkStation()?;
            },
            Command::Desktop => Self::shortcut(&[0x5b, 0x44], permitted)?,
            Command::TaskView => Self::shortcut(&[0x5b, 0x09], permitted)?,
            Command::TaskManager => Self::shortcut(&[0x11, 0x10, 0x1b], permitted)?,
        }
        Ok(())
    }
    fn pointers_available(&self) -> bool {
        pointer::available()
    }
    /// The window under a desktop point belongs to the process that started
    /// this control (a viewer of this host): synthetic pointers there would
    /// be captured and sent again.
    fn origin_at(&self, (px, py): (i32, i32)) -> bool {
        let mut pid = 0;
        unsafe {
            let window = WindowFromPoint(windows::Win32::Foundation::POINT { x: px, y: py });
            GetWindowThreadProcessId(window, Some(&mut pid));
        }
        pid != 0 && pid == self.origin
    }
    fn failed(&self) -> bool {
        self.hid_failed
    }
    fn reset_device(&mut self) {
        // Closing the old file triggers driver neutralization. Also discharge
        // owned Win32 key/button state; never repeat a down or a pointer movement.
        self.device.take();
        if self.mouse_route == Some(MouseRoute::Hid) {
            self.mouse_route = Some(MouseRoute::System);
        }
        self.hid_failed = false;
        self.probes = 0;
        self.probe_at = Instant::now() + Duration::from_secs(1);
    }
}
