//! Where the viewer's fingers become the host's keyboard and mouse.
//!
//! Taking control is a request for the session's control token (`SESSION`
//! `ControlTurn`), the way the desktop client and the browser do it: the host
//! applies one participant's input at a time, and a take is refused — with a
//! reason — while somebody else holds it or the device was not shared for
//! control (`docs/protocol/v2-design.md` §4.2). Only then do `INPUT` frames go
//! out, on the control channel.
//!
//! What the host grants and who holds the token arrive on the session channel
//! as `PERMISSIONS` and `PARTICIPANTS`; both are read here so the interface can
//! say why a take would not work before it is attempted.

use prost::Message as _;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use crate::session;

/// How long an answer to a take may take to arrive. The host answers straight
/// away (`src/features/stream_control/control_turn.rs`), so this is the time a
/// link gets to deliver one word before the toggle stops waiting.
const TURN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
/// The most held keys and buttons. A phone has no reason to hold more, and the
/// host drops a stream that saturates its queue.
const MAX_HELD: usize = 8;
/// Quiet time after which a held key or button is re-announced.
const HEARTBEAT: std::time::Duration = std::time::Duration::from_millis(50);

/// `PARTICIPANTS` (`src/protocol/participants.rs`), as far as a controller
/// needs it.
#[derive(Clone, PartialEq, prost::Message)]
struct ParticipantsList {
    #[prost(message, repeated, tag = "1")]
    participants: Vec<ParticipantEntry>,
    #[prost(uint64, tag = "2")]
    controlling: u64,
}

#[derive(Clone, PartialEq, prost::Message)]
struct ParticipantEntry {
    #[prost(uint64, tag = "1")]
    id: u64,
    #[prost(string, tag = "2")]
    nickname: String,
    #[prost(bool, tag = "6")]
    control: bool,
    #[prost(bool, tag = "7")]
    you: bool,
}

/// `PERMISSIONS` (`src/protocol/host_event.rs`).
#[derive(Clone, PartialEq, prost::Message)]
struct Permissions {
    #[prost(string, repeated, tag = "1")]
    grants: Vec<String>,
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

pub struct ControlChannel {
    /// `INPUT` frames, handed to the control channel's sender.
    input: Mutex<Option<tokio::sync::mpsc::UnboundedSender<Vec<u8>>>>,
    /// Session-channel requests (the control token), the same queue the stream
    /// settings use.
    session: Mutex<Option<tokio::sync::mpsc::UnboundedSender<Vec<u8>>>>,
    /// The last `PERMISSIONS` the host sent.
    grants: Mutex<Vec<String>>,
    /// The token holder and this controller's own participant id, from the
    /// last `PARTICIPANTS`.
    holder: Mutex<(u64, u64)>,
    /// The holder's nickname, for the sentence a refusal is worded with.
    holder_name: Mutex<String>,
    state: Mutex<State>,
    /// Held keys and buttons, so a release on disconnect reaches the host and
    /// the heartbeat knows there is something to keep alive.
    held_keys: Mutex<Vec<u32>>,
    held_buttons: Mutex<Vec<u32>>,
    /// Sequences for this controller's session-channel requests.
    sequence: AtomicI64,
    /// When the last input frame went out.
    quiet_since: Mutex<std::time::Instant>,
    /// The take this controller is waiting on, and when it was asked.
    pending_take: Mutex<Option<(i64, std::time::Instant)>>,
}

impl Default for ControlChannel {
    fn default() -> Self {
        Self::new()
    }
}

impl ControlChannel {
    pub fn new() -> Self {
        Self {
            input: Mutex::new(None),
            session: Mutex::new(None),
            grants: Mutex::new(Vec::new()),
            holder: Mutex::new((0, 0)),
            holder_name: Mutex::new(String::new()),
            state: Mutex::new(State::Viewing),
            held_keys: Mutex::new(Vec::new()),
            held_buttons: Mutex::new(Vec::new()),
            sequence: AtomicI64::new(0),
            quiet_since: Mutex::new(std::time::Instant::now()),
            pending_take: Mutex::new(None),
        }
    }

    pub fn state(&self) -> State {
        self.state.lock().map(|state| state.clone()).unwrap_or(State::Viewing)
    }

    /// Whether the host granted `control` in this session. Until the first
    /// `PERMISSIONS` arrives the answer is "maybe": the host sends it right
    /// after the handshake, and the toggle stays usable so a tap that came
    /// first is not lost.
    pub fn granted(&self) -> bool {
        let grants = self.grants.lock().map(|grants| grants.clone()).unwrap_or_default();
        grants.is_empty() || grants.iter().any(|cap| cap == farwing_protocol::caps::CONTROL)
    }

    /// Who holds the token, when it is not this controller: the sentence the
    /// toggle shows instead of asking.
    pub fn held_by(&self) -> Option<String> {
        let (holder, you) = *self.holder.lock().ok()?;
        if holder == 0 || holder == you {
            return None;
        }
        let name = self.holder_name.lock().ok()?.clone();
        Some(if name.trim().is_empty() {
            "其他参与者正在控制".to_owned()
        } else {
            format!("{name} 正在控制")
        })
    }

    /// Wire the session channel's queue (control-token requests).
    pub fn bind_session(&self, sender: tokio::sync::mpsc::UnboundedSender<Vec<u8>>) {
        if let Ok(mut slot) = self.session.lock() {
            *slot = Some(sender);
        }
    }

    /// Wire the control channel's queue (`INPUT` frames).
    pub fn bind_input(&self, sender: tokio::sync::mpsc::UnboundedSender<Vec<u8>>) {
        if let Ok(mut slot) = self.input.lock() {
            *slot = Some(sender);
        }
    }

    /// Ask the host for the token. Returns whether the request left; a refusal
    /// arrives later as a new [`State`], and so does silence: a take that is
    /// never answered stops being "asking" once [`TURN_WAIT`] has passed.
    pub fn take(&self) -> bool {
        if let Ok(mut state) = self.state.lock() {
            *state = State::Asking;
        }
        let sequence = self.next_sequence();
        let frame = session::request(
            sequence,
            session::SessionBody::ControlTurn(session::TurnRequest {
                take: true,
                automatic: false,
                ask: false,
            }),
        );
        let sent = self.send_session(frame);
        if sent
            && let Ok(mut pending) = self.pending_take.lock()
        {
            *pending = Some((sequence, std::time::Instant::now()));
        }
        sent
    }

    /// Give up on a take the host never answered. A refusal names a reason;
    /// silence means the link is not delivering, and the toggle must not stay
    /// "asking" for the rest of the session. Called from the viewer's frame,
    /// which is the only clock this module has.
    pub fn settle_turn(&self) {
        let waited = match self.pending_take.lock() {
            Ok(pending) => match *pending {
                Some((_, asked)) => asked.elapsed(),
                None => return,
            },
            Err(_) => return,
        };
        if waited < TURN_TIMEOUT {
            return;
        }
        if let Ok(mut pending) = self.pending_take.lock() {
            *pending = None;
        }
        self.stop_sending("被控端没有回应控制请求".to_owned());
    }

    /// Give the token back, letting go of everything held first: the host
    /// injects what it is told, and a key released after the hand-over would
    /// be applied for whoever holds it next (or for nobody).
    pub fn release(&self) {
        for frame in self.let_go() {
            self.send_input(frame);
        }
        let sequence = self.next_sequence();
        let frame = session::request(
            sequence,
            session::SessionBody::ControlTurn(session::TurnRequest {
                take: false,
                automatic: false,
                ask: false,
            }),
        );
        if let Ok(mut pending) = self.pending_take.lock() {
            *pending = None;
        }
        if let Ok(mut state) = self.state.lock() {
            *state = State::Viewing;
        }
        self.send_session(frame);
    }

    /// A frame from the host's session channel: the token answer, the
    /// capabilities, or the participant list.
    pub fn absorb(&self, bytes: &[u8]) {
        let Ok((header, body)) = farwing_protocol::peer::decode(bytes) else {
            return;
        };
        match header.frame_type() {
            Some(farwing_protocol::peer::FrameType::Permissions) => {
                if let Ok(permissions) = Permissions::decode(body)
                    && let Ok(mut grants) = self.grants.lock()
                {
                    *grants = farwing_protocol::caps::normalize(&permissions.grants);
                }
            }
            Some(farwing_protocol::peer::FrameType::Participants) => {
                let Ok(list) = ParticipantsList::decode(body) else {
                    return;
                };
                let you = list
                    .participants
                    .iter()
                    .find(|entry| entry.you)
                    .map(|entry| entry.id)
                    .unwrap_or(0);
                if let Ok(mut holder) = self.holder.lock() {
                    *holder = (list.controlling, you);
                }
                if let Ok(mut name) = self.holder_name.lock() {
                    *name = list
                        .participants
                        .iter()
                        .find(|entry| entry.id == list.controlling)
                        .map(|entry| entry.nickname.clone())
                        .unwrap_or_default();
                }
                // Somebody else holds it, or the host took ours back: either
                // way this controller stops sending.
                let holding = list.controlling != 0 && list.controlling == you;
                if !holding && matches!(self.state(), State::Holding | State::Asking) {
                    self.stop_sending(if list.controlling == 0 {
                        "被控端收回了键鼠控制权".to_owned()
                    } else {
                        self.held_by().unwrap_or_else(|| "其他参与者正在控制".to_owned())
                    });
                }
            }
            Some(farwing_protocol::peer::FrameType::Session) => self.absorb_session(bytes),
            _ => {}
        }
    }

    /// The answer to a take, or a refusal of one.
    fn absorb_session(&self, bytes: &[u8]) {
        let Some(received) = session::decode(bytes) else {
            return;
        };
        let pending = self
            .pending_take
            .lock()
            .ok()
            .and_then(|pending| pending.map(|(sequence, _)| sequence));
        if received.request_id == 0 || Some(i64::from(received.request_id)) != pending {
            return;
        }
        if let Ok(mut pending) = self.pending_take.lock() {
            *pending = None;
        }
        match received.error {
            Some(error) => {
                let text = refusal_text(&error);
                self.stop_sending(text.clone());
                if let Ok(mut state) = self.state.lock() {
                    *state = State::Refused(text);
                }
            }
            None => {
                // A take of a token somebody else holds is not refused: the
                // host answers every take, and the participant list is what
                // says who got it. Confirm from our own bookkeeping.
                if let Ok(mut state) = self.state.lock()
                    && matches!(*state, State::Asking)
                {
                    *state = State::Holding;
                }
            }
        }
    }

    /// Stop sending and release what was held, saying why.
    fn stop_sending(&self, why: String) {
        for frame in self.let_go() {
            self.send_input(frame);
        }
        if let Ok(mut state) = self.state.lock() {
            *state = State::Refused(why);
        }
    }

    /// One gesture's worth of actions, as `INPUT` frames.
    pub fn send_actions(&self, actions: &[crate::ui::gesture::Action]) {
        if self.state() != State::Holding {
            return;
        }
        for action in actions {
            let frame = match *action {
                crate::ui::gesture::Action::Move { x, y } => crate::input::absolute(None, x, y),
                crate::ui::gesture::Action::Button { button, down } => {
                    if let Ok(mut held) = self.held_buttons.lock() {
                        if down {
                            if held.len() < MAX_HELD && !held.contains(&button) {
                                held.push(button);
                            }
                        } else {
                            held.retain(|held| *held != button);
                        }
                    }
                    crate::input::button(button, down)
                }
                crate::ui::gesture::Action::Wheel { dx, dy } => crate::input::wheel(dx, dy),
            };
            self.send_input(frame);
        }
    }

    /// A key from the key bar, with `modifiers` held around it.
    pub fn tap_key(&self, usage: u32, modifiers: &[u32]) {
        if self.state() != State::Holding {
            return;
        }
        for modifier in modifiers {
            self.send_input(crate::input::key_press(*modifier, true, false));
        }
        self.send_input(crate::input::key_press(usage, true, false));
        self.send_input(crate::input::key_press(usage, false, false));
        for modifier in modifiers.iter().rev() {
            self.send_input(crate::input::key_press(*modifier, false, false));
        }
    }

    /// Let go of everything held, without giving the token back: used when the
    /// picture loses the fingers that were driving it (the app went to the
    /// background, the viewer closed).
    pub fn let_go(&self) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
        let buttons = self
            .held_buttons
            .lock()
            .map(|mut held| std::mem::take(&mut *held))
            .unwrap_or_default();
        for button in buttons {
            frames.push(crate::input::button(button, false));
        }
        let keys = self
            .held_keys
            .lock()
            .map(|mut held| std::mem::take(&mut *held))
            .unwrap_or_default();
        for usage in keys {
            frames.push(crate::input::key_press(usage, false, false));
        }
        frames
    }

    /// A heartbeat if anything is held and the channel has been quiet: the
    /// host releases held keys after `max(150 ms, 3×RTT)`, and a finger that
    /// rests on the picture sends nothing at all.
    pub fn heartbeat(&self) {
        if self.state() != State::Holding {
            return;
        }
        let holding = self
            .held_buttons
            .lock()
            .map(|held| !held.is_empty())
            .unwrap_or(false)
            || self
                .held_keys
                .lock()
                .map(|held| !held.is_empty())
                .unwrap_or(false);
        if !holding {
            return;
        }
        let quiet = self
            .quiet_since
            .lock()
            .map(|at| at.elapsed())
            .unwrap_or_default();
        if quiet >= HEARTBEAT {
            self.send_input(crate::input::heartbeat());
        }
    }

    fn send_input(&self, frame: Vec<u8>) {
        let Ok(slot) = self.input.lock() else {
            return;
        };
        let Some(sender) = slot.as_ref() else {
            return;
        };
        if sender.send(frame).is_ok()
            && let Ok(mut quiet) = self.quiet_since.lock()
        {
            *quiet = std::time::Instant::now();
        }
    }

    fn send_session(&self, frame: Vec<u8>) -> bool {
        let Ok(slot) = self.session.lock() else {
            return false;
        };
        let Some(sender) = slot.as_ref() else {
            if let Ok(mut state) = self.state.lock() {
                *state = State::Refused("会话已断开".to_owned());
            }
            return false;
        };
        sender.send(frame).is_ok()
    }

    fn next_sequence(&self) -> i64 {
        self.sequence.fetch_add(1, Ordering::Relaxed) + 1
    }
}

/// Why the host refused a take, in the interface language
/// (`src/features/stream_control/control_turn.rs` refusal keys).
pub fn refusal_text(error: &farwing_protocol::peer::PeerError) -> String {
    use farwing_protocol::peer::error_code;
    match (error.code.as_str(), error.reason.as_str()) {
        (_, "held") => "其他参与者正在控制".to_owned(),
        (_, "not_allowed") => "你没有这台设备的键鼠控制权限".to_owned(),
        (_, "shared") => "多人连接时请手动开启键鼠控制".to_owned(),
        (_, "declined") => "被控端拒绝了控制请求".to_owned(),
        (_, "unavailable") => "本次连接不能控制被控端".to_owned(),
        (error_code::BUSY, _) => "被控端正在忙".to_owned(),
        _ => "被控端未允许键盘和鼠标控制".to_owned(),
    }
}

/// The heartbeat task: 15 ms checks, a keep-alive only when something is held
/// and the channel has gone quiet.
pub fn spawn_heartbeat(control: Arc<ControlChannel>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_millis(15));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            if Arc::strong_count(&control) <= 1 {
                return;
            }
            control.heartbeat();
        }
    });
}

/// How long a take waits for an answer before the interface gives up.
pub const TURN_WAIT: std::time::Duration = TURN_TIMEOUT;

#[cfg(test)]
mod tests {
    use super::*;

    /// The control channel with both of its queues wired, the way a session
    /// wires them; the session queue is dropped here, which is what a closed
    /// session looks like.
    fn channel() -> (Arc<ControlChannel>, tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>) {
        let (input, received) = tokio::sync::mpsc::unbounded_channel();
        let (session, requests) = tokio::sync::mpsc::unbounded_channel();
        let control = Arc::new(ControlChannel::new());
        control.bind_input(input);
        control.bind_session(session);
        // The requests are what the host would read; the tests that care hold
        // the receiver with `channel_with_requests`.
        drop(requests);
        (control, received)
    }

    fn channel_with_requests() -> (
        Arc<ControlChannel>,
        tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
        tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    ) {
        let (input, received) = tokio::sync::mpsc::unbounded_channel();
        let (session, requests) = tokio::sync::mpsc::unbounded_channel();
        let control = Arc::new(ControlChannel::new());
        control.bind_input(input);
        control.bind_session(session);
        (control, received, requests)
    }

    fn permissions(grants: &[&str]) -> Vec<u8> {
        farwing_protocol::peer::encode(
            farwing_protocol::peer::FrameType::Permissions,
            0,
            0,
            &Permissions {
                grants: grants.iter().map(|cap| (*cap).to_owned()).collect(),
            }
            .encode_to_vec(),
        )
    }

    fn participants(controlling: u64, you: u64) -> Vec<u8> {
        farwing_protocol::peer::encode(
            farwing_protocol::peer::FrameType::Participants,
            0,
            0,
            &ParticipantsList {
                participants: vec![
                    ParticipantEntry {
                        id: you,
                        nickname: "我".to_owned(),
                        control: true,
                        you: true,
                    },
                    ParticipantEntry {
                        id: 7,
                        nickname: "客厅".to_owned(),
                        control: true,
                        you: false,
                    },
                ],
                controlling,
            }
            .encode_to_vec(),
        )
    }

    /// Nothing goes out while watching: the host drops a non-holder's input,
    /// but a phone that streams frames at nobody is still wrong.
    #[test]
    fn viewing_sends_nothing() {
        let (control, mut received) = channel();
        control.send_actions(&[crate::ui::gesture::Action::Button {
            button: 1,
            down: true,
        }]);
        control.tap_key(crate::ui::keys::usage::ENTER, &[]);
        assert!(received.try_recv().is_err());
    }

    /// The capability the host granted decides whether a take is offered at
    /// all, and `PERMISSIONS` is what says so.
    #[test]
    fn the_grant_decides_whether_control_is_offered() {
        let (control, _received) = channel();
        assert!(control.granted(), "before the first PERMISSIONS arrives");
        control.absorb(&permissions(&["view", "control"]));
        assert!(control.granted());
        control.absorb(&permissions(&["view", "audio"]));
        assert!(!control.granted());
    }

    /// Somebody else holding the token is named, so the interface can say who
    /// before the tap is wasted on a refusal.
    #[test]
    fn another_holder_is_named() {
        let (control, _received, _requests) = channel_with_requests();
        control.absorb(&participants(0, 42));
        assert!(control.held_by().is_none(), "nobody controls");
        control.absorb(&participants(42, 42));
        assert!(control.held_by().is_none(), "we do");
        control.absorb(&participants(7, 42));
        assert_eq!(control.held_by().as_deref(), Some("客厅 正在控制"));
    }

    /// Losing the token stops the input and says so.
    #[test]
    fn losing_the_token_stops_the_input() {
        let (control, mut received, _requests) = channel_with_requests();
        control.absorb(&participants(42, 42));
        let _ = control.take();
        control.absorb(&session_answer(1, None));
        assert_eq!(control.state(), State::Holding);
        let _ = received.try_recv();
        control.absorb(&participants(0, 42));
        assert!(matches!(control.state(), State::Refused(_)));
        control.tap_key(crate::ui::keys::usage::ENTER, &[]);
        assert!(received.try_recv().is_err());
    }

    fn session_answer(request_id: u32, error: Option<&str>) -> Vec<u8> {
        let flags = farwing_protocol::peer::flags::RESPONSE
            | if error.is_some() {
                farwing_protocol::peer::flags::ERROR
            } else {
                0
            };
        let body = match error {
            Some(code) => farwing_protocol::peer::PeerError {
                code: code.to_owned(),
                reason: "held".to_owned(),
            }
            .encode_to_vec(),
            None => session::SessionMessage { body: None }.encode_to_vec(),
        };
        farwing_protocol::peer::encode(
            farwing_protocol::peer::FrameType::Session,
            flags,
            request_id,
            &body,
        )
    }

    /// A refusal is kept as the sentence the interface shows, not as a code.
    #[test]
    fn a_refused_take_is_worded_for_the_user() {
        let (control, _received, _requests) = channel_with_requests();
        control.absorb(&participants(7, 42));
        let _ = control.take();
        control.absorb(&session_answer(1, Some("busy")));
        assert_eq!(control.state(), State::Refused("其他参与者正在控制".to_owned()));
    }

    /// A held button is let go before the token is given back.
    #[tokio::test]
    async fn giving_the_token_back_lets_go_of_everything() {
        let (control, mut received, _requests) = channel_with_requests();
        control.absorb(&participants(42, 42));
        let _ = control.take();
        control.absorb(&session_answer(1, None));
        let _ = received.try_recv();
        control.send_actions(&[crate::ui::gesture::Action::Button {
            button: 1,
            down: true,
        }]);
        assert!(received.try_recv().is_ok());
        control.release();
        let frames: Vec<_> = std::iter::from_fn(|| received.try_recv().ok()).collect();
        assert!(
            frames
                .iter()
                .any(|frame| frame == &crate::input::button(1, false)),
            "the left button is released before the token goes back"
        );
        assert_eq!(control.state(), State::Viewing);
    }
}
