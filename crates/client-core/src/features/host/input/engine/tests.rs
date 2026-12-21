//! Real channel gating, per-owner releases and input state with an in-memory device.
use super::super::{
    Access, Backend, Hub, Receiver, Shared, Worker,
    pointers::{Inject, PenPoint, TouchPoint},
};
use super::*;
use crate::features::host::participants;
use crate::protocol::input::{self, InputKind, Key};
use std::sync::{Arc, atomic::AtomicBool, mpsc};

const A: u32 = keyboard::KEYBOARD | 4;
const B: u32 = keyboard::KEYBOARD | 5;

#[derive(Default)]
struct Device {
    keys: Vec<(u32, bool)>,
    reports: Vec<Vec<u32>>,
    buttons: Vec<u8>,
    moves: Vec<(i32, i32)>,
    use_reports: bool,
    failed: bool,
}

impl Injector for Device {
    type ReportKey = u32;

    fn report_key(&self, usage: u32) -> Option<u32> {
        self.use_reports.then_some(usage)
    }
    fn keyboard_report(&mut self, _: u32, pressed: impl Iterator<Item = u32>) -> Result<()> {
        self.reports.push(pressed.collect());
        ensure!(!self.failed, "device gone");
        Ok(())
    }
    fn key(&mut self, usage: u32, down: bool) -> Result<()> {
        self.keys.push((usage, down));
        Ok(())
    }
    fn locks(&self) -> [bool; 3] {
        [false; 3]
    }
    fn button(&mut self, _: u8, _: bool, buttons: u8, _: bool) -> Result<()> {
        self.buttons.push(buttons);
        Ok(())
    }
    fn absolute(&mut self, position: (i32, i32), _: u8) -> Result<()> {
        self.moves.push(position);
        Ok(())
    }
    fn relative(&mut self, _: i32, _: i32, _: u8, _: &impl Fn() -> bool) -> Result<()> {
        unreachable!()
    }
    fn wheel(&mut self, _: i32, _: i32, _: u8) -> Result<()> {
        unreachable!()
    }
    fn command(&mut self, _: Command, _: bool, _: &impl Fn() -> bool) -> Result<()> {
        unreachable!()
    }
    fn pointers_available(&self) -> bool {
        false
    }
    fn origin_at(&self, _: (i32, i32)) -> bool {
        unreachable!()
    }
    fn failed(&self) -> bool {
        self.failed
    }
    fn reset_device(&mut self) {
        self.failed = false;
        self.use_reports = false;
    }
}

struct MouseOnly;
impl Inject for MouseOnly {
    fn touch(&mut self, _: &[TouchPoint]) -> Result<()> {
        unreachable!()
    }
    fn pen(&mut self, _: &PenPoint) -> Result<()> {
        unreachable!()
    }
    fn close(&mut self) {}
}

type Local = State<Device, MouseOnly>;

fn down(usage: u32) -> Event {
    Event::Key {
        usage,
        down: true,
        repeat: false,
    }
}

#[test]
fn held_keys_keep_the_down_route_and_failed_reports_owe_a_release() -> Result<()> {
    let mut state = Local::new(Device::default(), MouseOnly);
    state.native.use_reports = true;
    state.apply(down(A), &|| true)?;
    state.native.use_reports = false;
    state.apply(
        Event::Key {
            usage: A,
            down: true,
            repeat: true,
        },
        &|| true,
    )?;
    state.apply(down(B), &|| true)?;
    state.release()?;
    assert_eq!(state.native.reports, [vec![A], vec![]]);
    assert_eq!(state.native.keys, [(B, true), (B, false)]);
    state.native.use_reports = true;
    state.native.failed = true;
    assert!(state.apply(down(A), &|| true).is_err());
    state.release()?;
    assert_eq!(state.native.keys.last(), Some(&(A, false)));
    assert!(state.idle());
    Ok(())
}

#[test]
fn a_stall_neutralizes_keys_once_and_clears_backspace_early() -> Result<()> {
    let mut state = Local::new(Device::default(), MouseOnly);
    state.apply(down(A), &|| true)?;
    let stalled = Instant::now() - Duration::from_secs(1);
    state.last_input = stalled;
    state.last_heartbeat = stalled;
    state.tick()?;
    state.release()?;
    assert_eq!(state.native.keys, [(A, true), (A, false)]);
    state.hold_timeout(Duration::from_secs(5));
    state.apply(down(BACKSPACE), &|| true)?;
    state.last_key = stalled;
    state.last_input = stalled;
    state.tick()?;
    assert!(state.idle());
    assert_eq!(state.native.keys.last(), Some(&(BACKSPACE, false)));
    Ok(())
}

#[test]
fn a_touch_fallback_releases_on_cancel_or_geometry_change() -> Result<()> {
    let mut state = Local::new(Device::default(), MouseOnly);
    state.synchronize(Geometry {
        current: 2,
        screens: vec![Screen {
            id: 2,
            left: -200,
            top: -10,
            width: 200,
            height: 100,
        }],
    })?;
    let contact = Event::Touch {
        screen: 2,
        contacts: vec![TouchContact {
            id: 4,
            phase: TouchPhase::Down,
            x: 1.0,
            y: 0.5,
            pressure: 0.,
            width: 0.,
            height: 0.,
            orientation: 0,
        }],
    };
    state.apply(contact.clone(), &|| true)?;
    state.apply(Event::PointerCancel, &|| true)?;
    state.apply(contact, &|| true)?;
    state.synchronize(Geometry::default())?;
    assert_eq!(state.native.moves, [(-1, 40); 2]);
    assert_eq!(state.native.buttons, [1, 0, 1, 0]);
    assert!(state.idle());
    Ok(())
}

impl Backend for Local {
    fn supports_key(usage: u32) -> bool {
        keyboard::physical(usage)
    }
    fn new(_: bool, _: impl Fn() -> bool) -> Result<Self> {
        Ok(Self::new(Device::default(), MouseOnly))
    }
    fn service(&self) -> bool {
        false
    }
    fn healthy(&self) -> bool {
        true
    }
    fn backend(&self) -> &str {
        "memory"
    }
    fn synchronize(&mut self, geometry: Geometry) -> Result<()> {
        State::synchronize(self, geometry)
    }
    fn apply(
        &mut self,
        events: Vec<Event>,
        _: Geometry,
        hold: Duration,
        permitted: impl Fn() -> bool,
    ) -> Result<()> {
        self.hold_timeout(hold);
        for event in events {
            State::apply(self, event, &permitted)?;
        }
        Ok(())
    }
    fn release(&mut self) -> Result<()> {
        State::release(self)
    }
    fn tick(&mut self) -> Result<()> {
        State::tick(self)
    }
}

struct Owner(u64);
impl Access for Owner {
    fn requested(&self) -> bool {
        true
    }
    fn granted(&self, cap: &str) -> bool {
        cap == farwing_protocol::caps::CONTROL
    }
    fn participant(&self) -> Option<u64> {
        Some(self.0)
    }
    fn input_status(&self, _: Option<&str>, error: Option<String>) {
        assert!(error.is_none(), "{error:?}");
    }
    fn record_control(&self) {}
}

// Drive the input thread one step at a time to control the exact handover point.
fn worker(id: u64) -> (Receiver, Worker) {
    let shared = Arc::new(Shared {
        gate: Default::default(),
        lease: Box::new(Owner(id)),
        supports_key: Local::supports_key,
        cancel: tokio_util::sync::CancellationToken::new(),
        done: Default::default(),
        connected: Arc::new(AtomicBool::new(true)),
        geometry: Box::new(Geometry::default),
        round_trip: Box::new(|| None),
        controlled: Default::default(),
    });
    (
        Receiver {
            shared: shared.clone(),
            tx: mpsc::sync_channel(1).0,
        },
        Worker::new(shared),
    )
}

#[test]
fn handover_and_transport_loss_release_only_the_owner_and_discard_stale_events() -> Result<()> {
    let _serial = super::super::lock(&participants::SERIAL);
    let _a = participants::join(9301, Default::default(), || true, true);
    let _b = participants::join(9302, Default::default(), || true, true);
    let mut hub = Hub::<Local> {
        engine: None,
        owner: None,
        require_service: false,
    };
    let (a, mut first) = worker(9301);
    let (b, mut second) = worker(9302);
    a.bind(5);
    b.bind(7);
    let press = |usage| {
        input::encode(InputKind::Key(Key {
            usage,
            down: true,
            repeat: false,
        }))
    };
    participants::take_control(9301, false).unwrap();
    assert!(a.receive(5, &press(A))?);
    first.step(&mut hub);
    assert!(b.receive(7, &press(A))?);
    assert!(participants::release_control(9301));
    participants::take_control(9302, false).unwrap();
    assert!(b.receive(7, &press(B))?);
    second.step(&mut hub);
    first.step(&mut hub);
    assert_eq!(
        hub.engine.as_ref().unwrap().native.keys,
        [(A, true), (A, false), (B, true)]
    );
    assert!(b.receive(7, &press(A))?);
    b.transport_lost();
    second.step(&mut hub);
    assert_eq!(
        hub.engine.as_ref().unwrap().native.keys,
        [(A, true), (A, false), (B, true), (B, false)]
    );
    assert!(hub.engine.as_ref().unwrap().idle());
    Ok(())
}
