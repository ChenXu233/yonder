//! The phone's mapping of touch, keys and buttons onto the shared controller.
//!
//! The control token and its refusals, permission grants, the participant list,
//! which keys and buttons are held, their heartbeats and the release a lost
//! session owes the host all live in `farwing_client_core`: `StreamControlHandle`
//! decides who may control and `RemoteInput` sends the input. This module only
//! asks for the token, translates the phone's gestures and key bar into it, and
//! says in the interface's words what the shared state means.

use farwing_client_core::features::remote_input::{BUTTONS, MouseMode, RemoteInput};
use farwing_client_core::features::stream_control::controller::handle::StreamControlHandle;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Edge tracker for the input-blocking overlays and effective control state:
/// every transition of either flag owes a single unified release.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputGateState {
    pub overlay_blocked: bool,
    pub control_holding: bool,
}

impl InputGateState {
    pub fn update(&mut self, next: Self) -> bool {
        let changed = *self != next;
        *self = next;
        changed
    }
}

/// Whether this controller may drive the host right now, and why not.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Watching. Nothing is sent; the picture's gestures are local.
    Viewing,
    /// The token was asked for and the host has not answered.
    Asking,
    /// The token is ours: input is going out.
    Holding,
    /// The host said no, or took it back. The text says why, in Chinese.
    Refused(String),
}

/// The viewer's one input owner. A phone has a single touch surface, so every
/// key, button and touch this session sends belongs to this owner.
const OWNER: u64 = 1;

pub struct ControlChannel {
    handle: StreamControlHandle,
    clipboard: crate::clipboard::Clipboard,
    /// Screen this viewer is currently looking at: pointer coordinates go to
    /// this screen immediately even before the host's active display list
    /// catches up. Negative means follow the shared snapshot.
    viewed_screen: std::sync::atomic::AtomicI32,
    /// Wire mouse buttons handed to `RemoteInput` (`BUTTONS` codes, never
    /// Android `button_state` masks) and not yet paired with a release.
    held_mouse_buttons: AtomicU32,
    /// A blocking overlay pauses remote presses/moves/text while releases pass.
    input_blocked: AtomicBool,
}

impl ControlChannel {
    pub fn new(handle: StreamControlHandle, clipboard: crate::clipboard::Clipboard) -> Self {
        Self {
            handle,
            clipboard,
            viewed_screen: std::sync::atomic::AtomicI32::new(-1),
            held_mouse_buttons: AtomicU32::new(0),
            input_blocked: AtomicBool::new(false),
        }
    }

    pub fn input_blocked(&self) -> bool {
        self.input_blocked.load(Ordering::Acquire)
    }

    /// Open or close the unified overlay input gate. The rising edge owes one
    /// remote release so nothing already held on the host survives behind the overlay.
    pub fn set_input_blocked(&self, blocked: bool) {
        if self.input_blocked.swap(blocked, Ordering::AcqRel) != blocked && blocked {
            self.release_remote_inputs(&[]);
        }
    }

    pub fn set_viewed_screen(&self, screen_id: i32) {
        self.viewed_screen
            .store(screen_id, std::sync::atomic::Ordering::Relaxed);
    }

    /// What the viewer paints: the shared handle's mouse mode says whether
    /// control is active, the participant list says whether the host has
    /// granted the turn, and the last host notice is the refusal's reason.
    pub fn state(&self) -> State {
        let snapshot = self.handle.snapshot();
        if snapshot.mouse_mode == MouseMode::View {
            if let Some((_, message, _)) = &snapshot.remote_notice {
                return State::Refused(message.clone());
            }
            return State::Viewing;
        }
        if self.handle.participants().holds_control() {
            State::Holding
        } else {
            State::Asking
        }
    }

    /// Whether the host granted `control` in this session. Until the first
    /// `PERMISSIONS` arrives the answer is "maybe": the host sends it right
    /// after the handshake, and the toggle stays usable so a tap that came
    /// first is not lost.
    pub fn granted(&self) -> bool {
        self.handle.granted().is_none_or(|grants| {
            grants
                .iter()
                .any(|cap| cap == farwing_protocol::caps::CONTROL)
        })
    }

    /// Whether the host has sent its capabilities for this session.
    pub fn permissions_known(&self) -> bool {
        self.handle.granted().is_some()
    }

    /// The shared handle is ready to take the turn: the handshake is answered
    /// and the host has reported the screen this controller will drive.
    pub fn ready(&self) -> bool {
        self.handle.snapshot().ready
    }

    /// Who holds the token, when it is not this controller: the sentence the
    /// toggle shows instead of asking.
    pub fn held_by(&self) -> Option<String> {
        let name = self.handle.participants().controlled_by_other()?.nickname;
        Some(if name.trim().is_empty() {
            "其他参与者正在控制".to_owned()
        } else {
            format!("{name} 正在控制")
        })
    }

    /// Ask the host for the token. Returns whether the request left; a refusal
    /// arrives later as a new [`State`], and so does silence: the shared
    /// handle expires its own requests.
    ///
    /// `MouseMode::Local` is the absolute pointer the phone's gestures are:
    /// the finger names a position on the picture, it does not nudge a cursor.
    pub fn take(&self) -> bool {
        if !self.granted() || !self.ready() {
            return false;
        }
        match self.handle.set_mouse_mode(MouseMode::Local) {
            Ok(()) => {
                // The phone holds nothing while it is not controlling: the
                // first touch may go out at once.
                let mouse = self.handle.mouse();
                mouse.confirm_neutral(mouse.activation_generation());
                true
            }
            Err(error) => {
                log::warn!("control could not be taken: {error:#}");
                false
            }
        }
    }

    /// Kept for the viewer's frame: the shared handle expires a take that the
    /// host never answered on its own clock.
    pub fn settle_turn(&self) {}

    /// Give the token back. The shared handle releases what was held first.
    pub fn release(&self) {
        if let Err(error) = self.handle.set_mouse_mode(MouseMode::View) {
            log::warn!("control could not be released: {error:#}");
        }
    }

    /// Let go of everything held, without giving the token back: used when
    /// the picture loses the fingers that were driving it.
    pub fn release_inputs(&self) {
        self.release_remote_inputs(&[]);
    }

    /// Unified remote release: let go of what this channel handed to the sender
    /// plus any releases collected locally, then pause this owner on the shared
    /// input (releasing keys, touches and anything already on the wire). Keeps
    /// `MouseMode` and the token; never writes persisted preferences.
    pub fn release_remote_inputs(&self, local_unsent: &[crate::ui::gesture::Action]) {
        release_remote_inputs_to(self.handle.mouse(), &self.held_mouse_buttons, local_unsent);
    }

    #[cfg(test)]
    pub(crate) fn held_mouse_buttons_mask(&self) -> u32 {
        self.held_mouse_buttons.load(Ordering::Acquire)
    }

    /// The shared clipboard exchange is running and allowed to sync: the
    /// host negotiated it and this viewer holds control.
    pub fn can_paste(&self) -> bool {
        self.state() == State::Holding
            && self.granted()
            && !self.input_blocked()
            && self.clipboard.can_paste()
    }

    /// The editor's frame: once a submitted text has been offered, wait until
    /// the host had time to take the offer, then paste it with Ctrl+V.
    pub fn pasting(&self) -> bool {
        if !self.can_paste() {
            return false;
        }
        match self.clipboard.paste_due() {
            Some(true) => {
                self.tap_key(
                    crate::ui::keys::key(0x19),
                    &[crate::ui::keys::usage::CTRL_LEFT],
                );
                true
            }
            Some(false) => true,
            None => false,
        }
    }

    /// Only explicit submissions from the native editor reach this point.
    pub fn submit(&self, text: &str) -> Result<(), &'static str> {
        use crate::ui::keys::usage;
        if self.state() != State::Holding || !self.granted() {
            return Err("没有键鼠控制权");
        }
        if self.input_blocked() {
            return Err("输入面板已打开，远端输入已暂停");
        }
        if let Some(strokes) = crate::keyboard::strokes(text) {
            for (usage, shift) in strokes {
                self.tap_key(usage, if shift { &[usage::SHIFT_LEFT] } else { &[] });
            }
            return Ok(());
        }
        if !self.can_paste() {
            return Err("中文及长文本需要远端剪贴板权限");
        }
        self.clipboard.submit(text)
    }

    /// Android sends independent transitions for left/right modifiers and
    /// auto-repeat. Never start a held key with an orphaned repeat.
    pub fn physical_key(&self, usage: u32, down: bool, repeat: bool) {
        let mouse = self.handle.mouse();
        if !down {
            // Releases pierce permission/token gates; `RemoteInput::key` only
            // pairs a release with a key this owner actually holds.
            mouse.key(OWNER, usage, false);
            return;
        }
        if self.input_blocked() || self.state() != State::Holding || !self.granted() {
            return;
        }
        let pressed = mouse.owner_holds_key(OWNER, usage);
        if repeat != pressed {
            return;
        }
        mouse.key(OWNER, usage, true);
    }

    /// One gesture's worth of actions, as input the shared sender delivers.
    pub fn send_actions(&self, actions: &[crate::ui::gesture::Action]) {
        let allow_remote =
            self.state() == State::Holding && self.granted() && !self.input_blocked();
        let mouse = self.handle.mouse();
        let preferred = self
            .viewed_screen
            .load(std::sync::atomic::Ordering::Relaxed);
        let screen = if preferred >= 0 {
            preferred
        } else {
            self.handle
                .snapshot()
                .remote_display
                .map(|display| display.screen_id)
                .unwrap_or(0)
        };
        send_mouse_actions(
            mouse,
            &self.held_mouse_buttons,
            allow_remote,
            screen,
            actions,
        );
    }

    /// A key from the key bar, with `modifiers` held around it.
    pub fn tap_key(&self, usage: u32, modifiers: &[u32]) {
        if self.input_blocked() || self.state() != State::Holding || !self.granted() {
            return;
        }
        let mouse = self.handle.mouse();
        if mouse.owner_holds_key(OWNER, usage) {
            return;
        }
        let modifiers: Vec<u32> = modifiers
            .iter()
            .copied()
            .filter(|modifier| !mouse.owner_holds_key(OWNER, *modifier))
            .collect();
        for modifier in &modifiers {
            mouse.key(OWNER, *modifier, true);
        }
        mouse.key(OWNER, usage, true);
        mouse.key(OWNER, usage, false);
        for modifier in modifiers.iter().rev() {
            mouse.key(OWNER, *modifier, false);
        }
    }
}

/// Applies gesture actions to the shared sender with the permission/control
/// gate. Releases always pierce the gate and clear the ledger; `RemoteInput`
/// itself no-ops a `down: false` for a button its owner does not hold, so a
/// blocked `[DOWN, UP]` never turns into an orphan click.
pub(crate) fn send_mouse_actions(
    mouse: &RemoteInput,
    ledger: &AtomicU32,
    allow_remote: bool,
    screen: i32,
    actions: &[crate::ui::gesture::Action],
) {
    use crate::ui::gesture::Action;
    for action in actions {
        match *action {
            Action::Move { x, y } if allow_remote => {
                mouse.absolute(OWNER, screen, wire_unit(x), wire_unit(y));
            }
            Action::Wheel { dx, dy } if allow_remote => {
                mouse.wheel(OWNER, dx, dy);
            }
            Action::Button { button, down: true } if allow_remote => {
                if BUTTONS.contains(&button) {
                    ledger.fetch_or(button, Ordering::AcqRel);
                    mouse.button(OWNER, button, true);
                }
            }
            Action::Button {
                button,
                down: false,
            } => {
                if BUTTONS.contains(&button) {
                    mouse.button(OWNER, button, false);
                    ledger.fetch_and(!button, Ordering::AcqRel);
                }
            }
            _ => {}
        }
    }
}

/// Shared core of `ControlChannel::release_remote_inputs` (also usable on a
/// standalone `RemoteInput` in tests): union the sender ledger with local
/// unsent releases, emit their `down: false` while this owner may still own
/// them, then `pause_owner` so client-core releases keys, pointers and every
/// button already given to transport (`remote_held`).
pub(crate) fn release_remote_inputs_to(
    mouse: &RemoteInput,
    ledger: &AtomicU32,
    local_unsent: &[crate::ui::gesture::Action],
) {
    let mut buttons = ledger.swap(0, Ordering::AcqRel);
    for action in local_unsent {
        if let crate::ui::gesture::Action::Button {
            button,
            down: false,
        } = *action
            && BUTTONS.contains(&button)
        {
            buttons |= button;
        }
    }
    for button in BUTTONS {
        if buttons & button != 0 {
            mouse.button(OWNER, button, false);
        }
    }
    mouse.pause_owner(OWNER);
}

fn wire_unit(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(0.0, 0.999_999)
    } else {
        0.5
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use farwing_client_core::diagnostics::performance::PerformanceMonitor;
    use farwing_client_core::features::remote_input::{
        InputEvent, InputWork, KeyInput, QueuedInputEvent,
    };
    use farwing_client_core::features::stream_control::controller::handle::{
        ControlEndpoints, OutgoingControlMessage,
    };
    use farwing_client_core::features::stream_control::wire;
    use farwing_client_core::media::{ConnectionMediaOptions, LocalDisplayInfo};
    use farwing_client_core::protocol::host_event;
    use farwing_client_core::protocol::participants::{
        Participant, Participants, encode_participants,
    };
    use farwing_client_core::protocol::peer::{self, channel};
    use std::collections::BTreeSet;
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};

    /// Simulated host-side input state, advanced only by events actually popped
    /// from `RemoteInput` (so `remote_held` semantics match client-core).
    #[derive(Default, Debug)]
    pub(crate) struct WireHost {
        pub mask: u32,
        pub keys: BTreeSet<u32>,
        pub buttons: Vec<(u32, bool)>,
        pub key_events: Vec<(u32, bool)>,
        pub moves: usize,
        pub wheels: usize,
    }

    impl WireHost {
        pub fn apply(&mut self, event: &InputEvent) {
            match event {
                InputEvent::Button { button, down } => {
                    if *down {
                        self.mask |= *button;
                    } else {
                        self.mask &= !*button;
                    }
                    self.buttons.push((*button, *down));
                }
                InputEvent::Key {
                    key: KeyInput::Usage { usage, .. },
                    down,
                } => {
                    if *down {
                        self.keys.insert(*usage);
                    } else {
                        self.keys.remove(usage);
                    }
                    self.key_events.push((*usage, *down));
                }
                InputEvent::Absolute { .. } | InputEvent::Relative { .. } => self.moves += 1,
                InputEvent::Wheel { .. } => self.wheels += 1,
                _ => {}
            }
        }

        pub fn clear_edges(&mut self) {
            self.buttons.clear();
            self.key_events.clear();
            self.moves = 0;
            self.wheels = 0;
        }
    }

    struct NoopWake;

    impl Wake for NoopWake {
        fn wake(self: Arc<Self>) {}
    }

    /// Non-blocking poll of `RemoteInput::next`: ready immediately when the
    /// queue is non-empty, `None` on the first Pending without sleeping.
    pub(crate) fn poll_next(input: &RemoteInput) -> Option<QueuedInputEvent> {
        let waker = Waker::from(Arc::new(NoopWake));
        let mut cx = Context::from_waker(&waker);
        let fut = input.next();
        tokio::pin!(fut);
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(InputWork::Event(event)) => Some(event),
            Poll::Ready(InputWork::Recovery(_)) => panic!("unexpected input recovery"),
            Poll::Pending => None,
        }
    }

    pub(crate) fn drain(input: &RemoteInput, host: &mut WireHost) {
        while let Some(queued) = poll_next(input) {
            host.apply(&queued.event);
            input.complete(&queued, Ok(()));
        }
    }

    pub(crate) fn active_mouse_input() -> RemoteInput {
        let input = RemoteInput::default();
        input.set_keyboard_platform(farwing_protocol::Platform::Windows);
        input.set_ready(true);
        input.enable(MouseMode::Local, false).unwrap();
        input.confirm_neutral(input.activation_generation());
        input
    }

    pub(crate) struct Session {
        pub handle: StreamControlHandle,
        pub channel: Arc<ControlChannel>,
        pub mouse: RemoteInput,
        pub host: WireHost,
        pub outgoing: tokio::sync::mpsc::UnboundedReceiver<OutgoingControlMessage>,
        _replies: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    }

    impl Session {
        /// Real `StreamControlHandle` + `ControlChannel` holding `MouseMode::Local`,
        /// `control` grant and the control token (participant 11).
        pub fn new() -> Self {
            let profile = ConnectionMediaOptions::default()
                .resolve(LocalDisplayInfo::FALLBACK)
                .unwrap();
            let mouse = RemoteInput::default();
            mouse.set_keyboard_platform(farwing_protocol::Platform::Windows);
            let endpoints = ControlEndpoints {
                mouse: mouse.clone(),
                ..ControlEndpoints::watching()
            };
            let (handle, outgoing, replies) = StreamControlHandle::new(
                profile,
                PerformanceMonitor::new(""),
                endpoints,
                peer::hello(&[]),
            );
            handle.set_data_channel_open(channel::CONTROL, true);
            handle.set_data_channel_open(channel::SESSION, true);
            handle.set_transport_connected(true);
            let host_hello = peer::hello(&[]);
            handle
                .handle_protocol_message(&peer::hello_response(&host_hello, 7))
                .unwrap();
            handle
                .handle_protocol_message(&wire::push(wire::SessionBody::Displays(wire::Displays {
                    revision: 1,
                    active: 7,
                    displays: vec![wire::Display {
                        id: 7,
                        width: 1920,
                        height: 1080,
                        track: 0,
                        primary: true,
                        scale: 100,
                        ..Default::default()
                    }],
                })))
                .unwrap();
            mouse.set_keyboard_platform(farwing_protocol::Platform::Windows);
            let channel = Arc::new(ControlChannel::new(
                handle.clone(),
                crate::clipboard::Clipboard::default(),
            ));
            let mut session = Self {
                handle,
                channel,
                mouse,
                host: WireHost::default(),
                outgoing,
                _replies: replies,
            };
            session.grant_caps(&[farwing_protocol::caps::CONTROL]);
            assert!(
                session.channel.take(),
                "take control succeeds in test session"
            );
            session.set_turn(11, false);
            session.flush();
            assert_eq!(session.channel.state(), State::Holding);
            assert!(session.channel.granted());
            assert_eq!(session.mouse.mode(), MouseMode::Local);
            assert!(!session.mouse.waiting_for_neutral());
            session
        }

        pub fn grant_caps(&self, caps: &[&str]) {
            self.handle
                .handle_protocol_message(&host_event::encode_permissions(
                    caps.iter().map(|cap| (*cap).to_owned()).collect(),
                ))
                .unwrap();
        }

        pub fn set_turn(&self, controlling: u64, with_other: bool) {
            let mut participants = vec![Participant {
                id: 11,
                nickname: "me".to_owned(),
                control: true,
                you: true,
                ..Default::default()
            }];
            if with_other {
                participants.push(Participant {
                    id: 99,
                    nickname: "other".to_owned(),
                    control: true,
                    you: false,
                    ..Default::default()
                });
            }
            self.handle
                .handle_protocol_message(&encode_participants(&Participants {
                    participants,
                    controlling,
                }))
                .unwrap();
        }

        pub fn ack_outgoing(&mut self) {
            while let Ok(msg) = self.outgoing.try_recv() {
                if let Ok(Some(received)) = wire::decode(&msg.payload)
                    && !received.response
                    && received.request_id != 0
                {
                    self.handle
                        .handle_protocol_message(&wire::answer(received.request_id, Ok(())))
                        .unwrap();
                }
            }
        }

        pub fn flush(&mut self) {
            for _ in 0..4 {
                self.ack_outgoing();
                drain(&self.mouse, &mut self.host);
                if self.outgoing.is_empty() {
                    break;
                }
            }
            drain(&self.mouse, &mut self.host);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{Session, active_mouse_input, drain, poll_next};
    use super::*;
    use crate::ui::gesture::Action;
    use crate::ui::keys::usage;
    use std::sync::atomic::AtomicU32;

    const LEFT: u32 = 1;
    const RIGHT: u32 = 2;
    const MIDDLE: u32 = 16;

    #[test]
    fn edge_coordinates_stay_inside_the_open_unit_interval() {
        assert_eq!(super::wire_unit(1.0), 0.999_999);
        assert_eq!(super::wire_unit(-0.5), 0.0);
        assert_eq!(super::wire_unit(f64::NAN), 0.5);
    }

    #[test]
    fn input_gate_state_reports_only_edges() {
        let mut gate = InputGateState::default();
        assert_eq!(
            gate,
            InputGateState {
                overlay_blocked: false,
                control_holding: false
            }
        );
        assert!(!gate.update(InputGateState::default()));
        let overlay = InputGateState {
            overlay_blocked: true,
            control_holding: false,
        };
        assert!(gate.update(overlay));
        assert!(!gate.update(overlay));
        let both = InputGateState {
            overlay_blocked: true,
            control_holding: true,
        };
        assert!(gate.update(both));
        assert!(gate.update(InputGateState {
            overlay_blocked: false,
            control_holding: true,
        }));
        assert!(gate.update(InputGateState {
            overlay_blocked: false,
            control_holding: false,
        }));
        assert!(!gate.update(InputGateState::default()));
    }

    #[test]
    fn send_mouse_actions_pierces_gate_only_for_valid_releases() {
        let mouse = active_mouse_input();
        let ledger = AtomicU32::new(0);
        let mut host = super::test_support::WireHost::default();

        send_mouse_actions(
            &mouse,
            &ledger,
            true,
            7,
            &[
                Action::Move { x: 0.2, y: 0.3 },
                Action::Wheel { dx: 0, dy: 120 },
                Action::Button {
                    button: LEFT,
                    down: true,
                },
                Action::Button {
                    button: MIDDLE,
                    down: true,
                },
            ],
        );
        drain(&mouse, &mut host);
        assert_eq!(host.mask, LEFT | MIDDLE);
        assert_eq!(host.moves, 1);
        assert_eq!(host.wheels, 1);
        assert_eq!(ledger.load(Ordering::Relaxed), LEFT | MIDDLE);
        assert!(mouse.owner_holds_buttons(OWNER));

        host.clear_edges();
        send_mouse_actions(
            &mouse,
            &ledger,
            false,
            7,
            &[
                Action::Move { x: 0.9, y: 0.9 },
                Action::Wheel { dx: 0, dy: -120 },
                Action::Button {
                    button: LEFT,
                    down: true,
                },
                Action::Button {
                    button: LEFT,
                    down: false,
                },
                Action::Button {
                    button: RIGHT,
                    down: true,
                },
                // Android raw button_state values 4 and 8 are NOT wire codes.
                Action::Button {
                    button: 4,
                    down: false,
                },
                Action::Button {
                    button: 8,
                    down: true,
                },
                Action::Button {
                    button: MIDDLE,
                    down: false,
                },
            ],
        );
        drain(&mouse, &mut host);
        assert_eq!(host.buttons, [(LEFT, false), (MIDDLE, false)]);
        assert_eq!(host.moves, 0);
        assert_eq!(host.wheels, 0);
        assert_eq!(host.mask, 0, "wire net held mask returns to zero");
        assert_eq!(ledger.load(Ordering::Relaxed), 0);
        assert!(!mouse.owner_holds_buttons(OWNER));

        // Exact mixed batch while LEFT alone is held and allow_remote=false.
        host.clear_edges();
        send_mouse_actions(
            &mouse,
            &ledger,
            true,
            7,
            &[Action::Button {
                button: LEFT,
                down: true,
            }],
        );
        drain(&mouse, &mut host);
        assert_eq!(host.mask, LEFT);
        host.clear_edges();
        send_mouse_actions(
            &mouse,
            &ledger,
            false,
            7,
            &[
                Action::Move { x: 0.7, y: 0.6 },
                Action::Wheel { dx: 10, dy: -40 },
                Action::Button {
                    button: LEFT,
                    down: true,
                },
                Action::Button {
                    button: LEFT,
                    down: false,
                },
                Action::Button {
                    button: RIGHT,
                    down: true,
                },
            ],
        );
        drain(&mouse, &mut host);
        assert_eq!(
            host.buttons,
            [(LEFT, false)],
            "only LEFT down:false crossed the closed gate"
        );
        assert_eq!(host.moves, 0);
        assert_eq!(host.wheels, 0);
        assert_eq!(host.mask, 0);
        assert_eq!(ledger.load(Ordering::Relaxed), 0);

        // A blocked [DOWN, UP] pair never becomes an orphan click.
        host.clear_edges();
        send_mouse_actions(
            &mouse,
            &ledger,
            false,
            7,
            &[
                Action::Button {
                    button: RIGHT,
                    down: true,
                },
                Action::Button {
                    button: RIGHT,
                    down: false,
                },
            ],
        );
        drain(&mouse, &mut host);
        assert!(
            host.buttons.is_empty(),
            "no orphan click: {:?}",
            host.buttons
        );
        assert_eq!(host.mask, 0);
    }

    #[test]
    fn release_remote_inputs_to_covers_unsent_local_and_in_flight_presses() {
        let mouse = active_mouse_input();
        let ledger = AtomicU32::new(0);
        let mut host = super::test_support::WireHost::default();

        // LEFT held outside ledger's knowledge; RIGHT queued but never popped.
        mouse.button(OWNER, LEFT, true);
        send_mouse_actions(
            &mouse,
            &ledger,
            true,
            0,
            &[Action::Button {
                button: RIGHT,
                down: true,
            }],
        );
        assert_eq!(ledger.load(Ordering::Relaxed), RIGHT);
        release_remote_inputs_to(
            &mouse,
            &ledger,
            &[
                Action::Button {
                    button: LEFT,
                    down: false,
                },
                Action::Button {
                    button: 4,
                    down: false,
                },
            ],
        );
        assert_eq!(ledger.load(Ordering::Relaxed), 0);
        assert!(!mouse.owner_holds_buttons(OWNER));
        drain(&mouse, &mut host);
        assert_eq!(host.mask, 0);
        assert!(
            host.buttons.is_empty(),
            "DOWNs never popped by next() were dropped from queue, with no orphan UPs: {:?}",
            host.buttons
        );

        // In-flight DOWN popped by next() races release before complete().
        mouse.enable(MouseMode::Local, false).unwrap();
        assert!(
            !mouse.waiting_for_neutral(),
            "pause_owner keeps mode and neutral state"
        );
        send_mouse_actions(
            &mouse,
            &ledger,
            true,
            0,
            &[Action::Button {
                button: LEFT,
                down: true,
            }],
        );
        let in_flight = poll_next(&mouse).expect("in-flight DOWN handed to transport");
        // The DOWN reaches the host wire even though release happens next.
        host.apply(&in_flight.event);
        assert_eq!(host.mask, LEFT);
        release_remote_inputs_to(&mouse, &ledger, &[]);
        mouse.complete(&in_flight, Ok(()));
        drain(&mouse, &mut host);
        assert_eq!(
            host.mask, 0,
            "pause_owner UP retires remote_held after in-flight DOWN"
        );
        assert!(
            host.buttons
                .last()
                .is_some_and(|&(b, down)| b == LEFT && !down)
        );
        assert_eq!(ledger.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn control_channel_gates_and_release_on_real_stream_control_handle() {
        let mut s = Session::new();
        let a_key = crate::ui::keys::key(0x04);

        // Hold buttons and a physical key while allowed.
        s.channel.send_actions(&[
            Action::Button {
                button: LEFT,
                down: true,
            },
            Action::Button {
                button: MIDDLE,
                down: true,
            },
        ]);
        s.channel.physical_key(a_key, true, false);
        s.channel.physical_key(a_key, true, false); // repeat without pressed? repeat=false != pressed=true -> ignored
        s.flush();
        assert_eq!(s.host.mask, LEFT | MIDDLE);
        assert!(s.host.keys.contains(&a_key));
        assert_eq!(s.channel.held_mouse_buttons_mask(), LEFT | MIDDLE);

        // Revoke CONTROL grant: new presses, moves and wheels are blocked;
        // down:false (buttons and physical keys) and release pierce.
        s.grant_caps(&[]);
        assert!(!s.channel.granted());
        assert_eq!(
            s.channel.state(),
            State::Holding,
            "token/mode unchanged by grant revocation alone"
        );
        s.host.clear_edges();
        s.channel.send_actions(&[
            Action::Move { x: 0.5, y: 0.5 },
            Action::Wheel { dx: 0, dy: 120 },
            Action::Button {
                button: LEFT,
                down: true,
            },
            Action::Button {
                button: RIGHT,
                down: true,
            },
            Action::Button {
                button: MIDDLE,
                down: false,
            },
        ]);
        s.channel.physical_key(a_key, false, false);
        s.channel
            .physical_key(crate::ui::keys::usage::TAB, true, false);
        s.flush();
        assert_eq!(
            s.host.buttons,
            [(MIDDLE, false)],
            "only the release button edge crossed"
        );
        assert_eq!(s.host.moves, 0);
        assert_eq!(s.host.wheels, 0);
        assert!(
            !s.host.keys.contains(&a_key),
            "physical key up pierced missing grant"
        );
        assert!(
            !s.host.keys.contains(&crate::ui::keys::usage::TAB),
            "physical key down blocked"
        );
        assert_eq!(s.host.mask, LEFT, "LEFT stays held; MIDDLE released");

        // Key-bar taps and ASCII submissions are complete press pairs, not
        // bare releases: they must not slip through on token state alone.
        s.host.clear_edges();
        s.channel.tap_key(a_key, &[]);
        assert!(s.channel.submit("abc").is_err());
        s.flush();
        assert!(
            s.host.keys.is_empty(),
            "tap_key/submit blocked without control grant"
        );
        assert!(s.host.buttons.iter().all(|&(_, down)| !down));

        // Unified release while grant is still missing.
        s.channel.release_remote_inputs(&[Action::Button {
            button: RIGHT,
            down: false,
        }]);
        assert_eq!(s.channel.held_mouse_buttons_mask(), 0);
        assert!(!s.mouse.owner_holds_buttons(OWNER));
        assert_eq!(
            s.mouse.mode(),
            MouseMode::Local,
            "release_remote_inputs keeps MouseMode"
        );
        s.flush();
        assert_eq!(
            s.host.mask, 0,
            "release pierces permission gate on real handle"
        );
        assert!(s.host.keys.is_empty());
        assert!(
            s.host.buttons.iter().all(|&(_, down)| !down),
            "release emitted no press"
        );

        // Restore grant and verify the next clean tap is a complete pair.
        s.grant_caps(&[farwing_protocol::caps::CONTROL]);
        s.flush();
        assert!(s.channel.granted() && s.channel.state() == State::Holding);
        s.host.clear_edges();
        s.channel.send_actions(&[
            Action::Button {
                button: LEFT,
                down: true,
            },
            Action::Button {
                button: LEFT,
                down: false,
            },
        ]);
        s.flush();
        assert_eq!(s.host.buttons, [(LEFT, true), (LEFT, false)]);
        assert_eq!(s.host.mask, 0);

        // release_inputs() (android_input.rs Focused false / suspended / exiting) delegates.
        s.channel.send_actions(&[Action::Button {
            button: 32,
            down: true,
        }]);
        s.flush();
        assert_eq!(s.host.mask, 32);
        s.channel.release_inputs();
        assert_eq!(s.channel.held_mouse_buttons_mask(), 0);
        s.flush();
        assert_eq!(s.host.mask, 0);

        // Losing the token (PARTICIPANTS moves control to another participant)
        // changes state away from Holding; releases still clean everything.
        s.channel.send_actions(&[Action::Button {
            button: RIGHT,
            down: true,
        }]);
        s.flush();
        assert_eq!(s.host.mask, RIGHT);
        s.set_turn(99, true);
        s.flush();
        assert_ne!(s.channel.state(), State::Holding);
        assert_eq!(s.host.mask, 0, "losing token already released wire buttons");
        s.host.clear_edges();
        s.channel.send_actions(&[
            Action::Button {
                button: LEFT,
                down: true,
            },
            Action::Button {
                button: LEFT,
                down: false,
            },
        ]);
        s.channel.release_remote_inputs(&[Action::Button {
            button: RIGHT,
            down: false,
        }]);
        s.flush();
        assert_eq!(s.host.mask, 0, "wire mask zero after token loss");
        assert!(
            s.host.buttons.iter().all(|&(_, down)| !down),
            "no press while not Holding"
        );
        assert_eq!(s.channel.held_mouse_buttons_mask(), 0);
    }

    fn run_picture_frame(
        app: &mut crate::ControllerApp,
        ctx: &egui::Context,
        texture: &egui::TextureHandle,
        screen: egui::Rect,
        events: Vec<egui::Event>,
    ) {
        let input = egui::RawInput {
            screen_rect: Some(screen),
            focused: true,
            events,
            ..Default::default()
        };
        let control = app.control.clone();
        let mut action = crate::ui::viewer::ViewerAction::default();
        let mut tapped = false;
        let mut frame = ctx.run_ui(input, |ui| {
            crate::ui::viewer::picture(
                ui,
                &mut app.viewer,
                crate::ui::viewer::Picture {
                    texture: Some(texture),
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
                    alias: "test".to_owned(),
                    control: crate::ui::viewer::Control {
                        state: crate::ui::viewer::ControlState::Holding,
                        granted: true,
                        held_by: None,
                        mode: app.gesture.mode(),
                    },
                    cursor: None,
                    zoom: 1.0,
                    smart_gestures: true,
                    two_finger_right: true,
                    haptics: false,
                    latched: &[],
                },
                &mut action,
                &mut tapped,
                Some(&mut app.gesture),
                &mut |actions| {
                    if let Some(control) = &control {
                        control.send_actions(actions);
                    }
                },
            );
        });
        frame.textures_delta.clear();
    }

    fn hold_mouse_and_touch(
        app: &mut crate::ControllerApp,
        s: &mut Session,
        ctx: &egui::Context,
        texture: &egui::TextureHandle,
        screen: egui::Rect,
    ) {
        let hud = crate::ui::layout::Layout::new(crate::ui::layout::Input {
            area: screen,
            size: egui::vec2(1920.0, 1080.0),
            chrome: true,
            tools: 4,
            sheet: None,
            sheet_height: 0.0,
        });
        let pos = hud.target.center();
        run_picture_frame(
            app,
            ctx,
            texture,
            screen,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Middle,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        // Also a touch left drag on the gesture tracker itself, sent through channel.
        let touch_pos = (pos - hud.target.min).to_pos2();
        let mut touch_actions =
            app.gesture
                .down(77, touch_pos, hud.target.size(), std::time::Instant::now());
        touch_actions.extend(app.gesture.moved(
            77,
            touch_pos + egui::vec2(60.0, 0.0),
            hud.target.size(),
            std::time::Instant::now(),
        ));
        assert!(
            touch_actions.contains(&Action::Button {
                button: LEFT,
                down: true
            }),
            "touch drag pressed LEFT"
        );
        if let Some(control) = &app.control {
            control.send_actions(&touch_actions);
        }
        s.flush();
        assert_ne!(
            s.host.mask, 0,
            "precondition: remote buttons are held on wire"
        );
        assert!(
            s.mouse.owner_holds_buttons(1),
            "precondition: sender owner holds buttons"
        );
    }

    fn assert_clean_tap_on_channel(s: &mut Session) {
        s.host.clear_edges();
        s.channel.send_actions(&[
            Action::Button {
                button: LEFT,
                down: true,
            },
            Action::Button {
                button: LEFT,
                down: false,
            },
        ]);
        s.flush();
        assert_eq!(
            s.host.buttons,
            [(LEFT, true), (LEFT, false)],
            "clean tap is paired DOWN/UP"
        );
        assert_eq!(s.host.mask, 0);
        assert_eq!(s.channel.held_mouse_buttons_mask(), 0);
    }

    #[test]
    fn controller_app_release_entry_points_all_reach_real_sender() {
        use std::time::Instant;

        // 1) stop_input releases gesture + viewer mouse + latched + channel, keeps token/mode.
        {
            let mut s = Session::new();
            let mut app = crate::ControllerApp::load(None);
            let ctx = egui::Context::default();
            crate::ui::theme::configure(&ctx);
            let texture = ctx.load_texture(
                "t",
                egui::ColorImage::filled([16, 9], egui::Color32::GRAY),
                Default::default(),
            );
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 360.0));
            app.screen = crate::Screen::Viewer;
            app.control = Some(s.channel.clone());
            app.latched.toggle(usage::CTRL_LEFT);
            hold_mouse_and_touch(&mut app, &mut s, &ctx, &texture, screen);

            app.stop_input();
            assert_eq!(app.input_error, "");
            assert!(app.editor.is_none());
            assert!(app.latched.usages().is_empty());
            assert!(app.gesture.local_contacts_empty());
            assert_eq!(s.channel.held_mouse_buttons_mask(), 0);
            assert!(!s.mouse.owner_holds_buttons(1));
            assert!(
                app.control.is_some(),
                "stop_input does not drop control token channel"
            );
            assert_eq!(s.mouse.mode(), MouseMode::Local);
            s.flush();
            assert_eq!(s.host.mask, 0);
            assert_clean_tap_on_channel(&mut s);
        }

        // 2) release_remote_inputs with control == None still clears all local state.
        {
            let mut app = crate::ControllerApp::load(None);
            let size = egui::vec2(400.0, 300.0);
            app.gesture
                .down(1, egui::pos2(100.0, 100.0), size, Instant::now());
            app.gesture
                .moved(1, egui::pos2(180.0, 120.0), size, Instant::now());
            app.latched.toggle(usage::ALT_LEFT);
            app.release_remote_inputs();
            assert!(app.gesture.local_contacts_empty());
            assert!(app.latched.usages().is_empty());
        }

        // 3) handle_back on viewer.back layer releases and keeps session; next back closes.
        {
            let mut s = Session::new();
            let mut app = crate::ControllerApp::load(None);
            let ctx = egui::Context::default();
            crate::ui::theme::configure(&ctx);
            let texture = ctx.load_texture(
                "t",
                egui::ColorImage::filled([16, 9], egui::Color32::GRAY),
                Default::default(),
            );
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 360.0));
            app.screen = crate::Screen::Viewer;
            app.video_texture = Some(texture.clone());
            app.chrome.show();
            app.control = Some(s.channel.clone());
            hold_mouse_and_touch(&mut app, &mut s, &ctx, &texture, screen);

            let back_input = || egui::RawInput {
                screen_rect: Some(screen),
                focused: true,
                events: vec![egui::Event::Key {
                    key: egui::Key::BrowserBack,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            };
            let mut frame = ctx.run_ui(back_input(), |ui| app.handle_back(ui.ctx()));
            frame.textures_delta.clear();
            assert_eq!(
                app.screen,
                crate::Screen::Viewer,
                "first back dismisses chrome layer"
            );
            assert!(!app.chrome.visible());
            assert!(app.control.is_some());
            assert!(app.gesture.local_contacts_empty());
            assert!(app.latched.usages().is_empty());
            s.flush();
            assert_eq!(s.host.mask, 0, "viewer.back branch released remote buttons");

            // Hold again, then back when no layer is left -> close_session.
            hold_mouse_and_touch(&mut app, &mut s, &ctx, &texture, screen);
            let mut frame = ctx.run_ui(back_input(), |ui| app.handle_back(ui.ctx()));
            frame.textures_delta.clear();
            assert_eq!(app.screen, crate::Screen::Device);
            assert!(app.control.is_none(), "close_session took control");
            assert!(app.gesture.local_contacts_empty());
            assert_eq!(app.remote_input_gate, InputGateState::default());
            s.flush();
            assert_eq!(
                s.host.mask, 0,
                "close_session released before control.release()"
            );
            assert_eq!(
                s.mouse.mode(),
                MouseMode::View,
                "control.release() gave token back after UP+pause"
            );
        }

        // 4) Direct close_session with buttons on wire releases before transport/control teardown.
        {
            let mut s = Session::new();
            let mut app = crate::ControllerApp::load(None);
            app.control = Some(s.channel.clone());
            s.channel.send_actions(&[
                Action::Button {
                    button: LEFT,
                    down: true,
                },
                Action::Button {
                    button: MIDDLE,
                    down: true,
                },
            ]);
            s.flush();
            assert_eq!(s.host.mask, LEFT | MIDDLE);
            app.close_session();
            assert_eq!(s.channel.held_mouse_buttons_mask(), 0);
            assert!(app.control.is_none());
            assert!(app.gesture.local_contacts_empty());
            s.flush();
            assert_eq!(s.host.mask, 0, "wire buttons released by close_session");
        }
    }
}

#[cfg(test)]
mod input_blocked_tests {
    use super::test_support::Session;
    use super::*;
    use crate::ui::gesture::{Action, LEFT};

    #[test]
    fn input_blocked_gate_blocks_all_sources_but_releases_pierce() {
        let mut s = Session::new();
        let usage_a = crate::ui::keys::key(0x04);
        let usage_b = crate::ui::keys::key(0x05);

        // Baseline: not blocked, hardware key, tap_key and ASCII submit all work.
        s.channel.physical_key(usage_a, true, false);
        s.channel.tap_key(usage_b, &[]);
        s.channel.send_actions(&[Action::Button {
            button: LEFT,
            down: true,
        }]);
        s.flush();
        assert!(s.host.keys.contains(&usage_a));
        assert!(
            s.host.key_events.contains(&(usage_b, true))
                && s.host.key_events.contains(&(usage_b, false)),
            "tap_key sends down+up before block"
        );
        assert_ne!(s.host.mask & LEFT, 0);
        assert!(s.channel.submit("ok").is_ok());
        s.flush();
        assert_eq!(s.channel.state(), State::Holding);

        // Rising edge of input_blocked releases held keys and buttons on wire.
        s.channel.set_input_blocked(true);
        assert!(s.channel.input_blocked());
        s.flush();
        assert!(s.host.keys.is_empty(), "blocked edge releases held keys");
        assert_eq!(s.host.mask, 0, "blocked edge releases held buttons");
        assert_eq!(s.channel.held_mouse_buttons_mask(), 0);

        s.host.clear_edges();
        // Soft keyboard text, paste path, hardware keys and canvas actions all refused.
        assert!(s.channel.submit("abc").is_err());
        assert!(s.channel.submit("中文").is_err());
        assert!(!s.channel.can_paste());
        assert!(!s.channel.pasting());
        s.channel.physical_key(usage_a, true, false);
        s.channel
            .tap_key(usage_b, &[crate::ui::keys::usage::CTRL_LEFT]);
        s.channel.send_actions(&[
            Action::Move { x: 0.2, y: 0.3 },
            Action::Wheel { dx: 0, dy: 120 },
            Action::Button {
                button: LEFT,
                down: true,
            },
        ]);
        s.flush();
        assert!(s.host.keys.is_empty(), "no key press while blocked");
        assert!(
            s.host.key_events.is_empty(),
            "no key edges at all while blocked"
        );
        assert!(
            s.host.buttons.iter().all(|&(_, down)| !down),
            "no remote button DOWN while blocked"
        );
        assert_eq!(s.host.mask, 0);
        assert_eq!(s.host.moves, 0);
        assert_eq!(s.host.wheels, 0);

        // Releases pierce the block gate explicitly: place a key and button on
        // RemoteInput without going through the gate, then release via channel.
        s.mouse.key(OWNER, usage_a, true);
        s.mouse.button(OWNER, LEFT, true);
        s.flush();
        assert!(s.host.keys.contains(&usage_a));
        assert_ne!(s.host.mask & LEFT, 0);
        s.channel.physical_key(usage_a, false, false);
        s.channel.send_actions(&[Action::Button {
            button: LEFT,
            down: false,
        }]);
        s.flush();
        assert!(s.host.keys.is_empty(), "key release pierced input_blocked");
        assert_eq!(
            s.host.mask & LEFT,
            0,
            "button release pierced input_blocked"
        );

        // Repeated set_input_blocked(true) is idempotent and does not unblock.
        s.channel.set_input_blocked(true);
        assert!(s.channel.input_blocked());

        // Closing the gate restores clean single tap / key without stuck state.
        s.channel.set_input_blocked(false);
        assert!(!s.channel.input_blocked());
        s.host.clear_edges();
        s.channel.send_actions(&[
            Action::Button {
                button: LEFT,
                down: true,
            },
            Action::Button {
                button: LEFT,
                down: false,
            },
        ]);
        s.flush();
        assert_eq!(s.host.buttons, [(LEFT, true), (LEFT, false)]);
        assert_eq!(s.host.mask, 0);
    }
}
