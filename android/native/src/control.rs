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
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// Queue bounds for pending keyboard commands (text backlog is bounded and
/// surfaced, never silently dropped).
const KEY_QUEUE_MAX_ITEMS: usize = 256;
const KEY_QUEUE_MAX_BYTES: usize = 256 * 1024;
/// Characters of `TextKeys` typed per queue tick so `RemoteInput` (512 slots)
/// is never flooded by a 4096-code-unit string.
const KEY_STROKES_PER_TICK: usize = 32;
/// Time left after Ctrl+V is emitted before the host processes the next key:
/// host-side paste completion must win over a following Backspace/Enter.
pub(crate) const KEY_PASTE_SETTLE: Duration = Duration::from_millis(80);
/// Max wait for a paste window before failing the paste and cancelling queued
/// keys behind it (never deadlocks, never fires a stale Ctrl+V later).
pub(crate) const KEY_PASTE_TIMEOUT: Duration = Duration::from_secs(3);

/// One ordered unit of remote keyboard work in the unified serial FIFO.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SendCmd {
    /// Printable ASCII US-layout strokes `(usage, shift)`, typed as HID keys.
    TextKeys(VecDeque<(u32, bool)>),
    /// Non-ASCII text sent via clipboard offer -> paste window -> Ctrl+V -> settle.
    PasteText(String),
    /// One key tap with `modifiers` held around it.
    KeyTap { usage: u32, modifiers: Vec<u32> },
    /// Physical-style key transition (`down:false` bypasses FIFO on enqueue).
    RemoteKey {
        usage: u32,
        down: bool,
        repeat: bool,
    },
}

fn cmd_bytes(cmd: &SendCmd) -> usize {
    match cmd {
        SendCmd::TextKeys(s) => s.len().saturating_mul(4),
        SendCmd::PasteText(t) => t.len(),
        SendCmd::KeyTap { modifiers, .. } => 8 + modifiers.len() * 4,
        SendCmd::RemoteKey { .. } => 12,
    }
}

#[derive(Clone, Debug)]
struct ActivePaste {
    offer: u32,
    due: Instant,
    settle_until: Option<Instant>,
    abort_at: Instant,
}

#[derive(Default)]
struct KeyboardQueue {
    fifo: VecDeque<SendCmd>,
    /// In-flight paste sitting at the head of `fifo` until settle completes.
    paste: Option<ActivePaste>,
    bytes: usize,
    notice: Option<String>,
    /// Highest Segment submission sequence already accepted (dedup).
    last_segment_seq: u64,
}

impl KeyboardQueue {
    fn is_busy(&self) -> bool {
        !self.fifo.is_empty() || self.paste.is_some()
    }

    fn push(&mut self, cmd: SendCmd) -> Result<(), crate::ime::KeyInputError> {
        let bytes = cmd_bytes(&cmd);
        if self.fifo.len() >= KEY_QUEUE_MAX_ITEMS
            || self.bytes.saturating_add(bytes) > KEY_QUEUE_MAX_BYTES
        {
            return Err(crate::ime::KeyInputError::QueueFull);
        }
        self.bytes += bytes;
        self.fifo.push_back(cmd);
        self.notice = None;
        Ok(())
    }

    fn pop_front(&mut self) -> Option<SendCmd> {
        let cmd = self.fifo.pop_front()?;
        self.bytes = self.bytes.saturating_sub(cmd_bytes(&cmd));
        Some(cmd)
    }
}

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
    cursor_remote_active: AtomicBool,
    /// Unified serial keyboard FIFO (text/keys/paste) owned by this channel.
    keyboard_queue: std::sync::Mutex<KeyboardQueue>,
}

impl ControlChannel {
    pub fn new(handle: StreamControlHandle, clipboard: crate::clipboard::Clipboard) -> Self {
        Self {
            handle,
            clipboard,
            viewed_screen: std::sync::atomic::AtomicI32::new(-1),
            held_mouse_buttons: AtomicU32::new(0),
            input_blocked: AtomicBool::new(false),
            cursor_remote_active: AtomicBool::new(false),
            keyboard_queue: std::sync::Mutex::new(KeyboardQueue::default()),
        }
    }

    pub fn input_blocked(&self) -> bool {
        self.input_blocked.load(Ordering::Acquire)
    }

    /// Open or close the unified overlay input gate. The rising edge owes one
    /// remote release so nothing already held on the host survives behind the overlay.
    /// In software trackpad mode keep host cursor composition on (`StreamRequest.cursor=true`)
    /// without remote relative mode, so `mouse.absolute` still delivers positions while the
    /// host draws the single real cursor into the picture. Releases precede mode switches
    /// because switching `RemoteInput` modes runs `release_locked`.
    pub fn sync_trackpad_cursor_policy(&self, want_cursor_capture: bool) {
        let active = self.cursor_remote_active.load(Ordering::Acquire);
        let mouse = self.handle.mouse();
        if want_cursor_capture {
            // Never resurrect a suspended (`View`) session into Remote cursor capture.
            if mouse.mode() == MouseMode::View || self.state() != State::Holding {
                if mouse.mode() == MouseMode::View {
                    if mouse.relative_mode() {
                        mouse.set_relative_mode(false);
                    }
                    self.cursor_remote_active.store(false, Ordering::Release);
                }
                return;
            }
            if mouse.mode() != MouseMode::Remote {
                self.release_remote_inputs(&[]);
                if let Err(error) = self.handle.set_mouse_mode(MouseMode::Remote) {
                    log::warn!("trackpad cursor policy could not switch to Remote: {error:#}");
                    return;
                }
                mouse.set_relative_mode(false);
                self.cursor_remote_active.store(true, Ordering::Release);
            } else {
                if mouse.relative_mode() {
                    mouse.set_relative_mode(false);
                }
                self.cursor_remote_active.store(true, Ordering::Release);
            }
        } else if active {
            self.release_remote_inputs(&[]);
            // Only restore Local when still genuinely holding control and NOT
            // suspended to View (`suspend_mouse_control` leaves state Viewing).
            if mouse.mode() != MouseMode::View
                && self.state() == State::Holding
                && let Err(error) = self.handle.set_mouse_mode(MouseMode::Local)
            {
                log::warn!("trackpad cursor policy could not restore Local: {error:#}");
            }
            mouse.set_relative_mode(false);
            self.cursor_remote_active.store(false, Ordering::Release);
        }
    }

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

    pub fn remote_cursor_unit(&self) -> Option<(f32, f32)> {
        let cursor = self.handle.remote_cursor()?;
        let pos = cursor.sampled_position?;
        if pos[0].is_finite()
            && pos[1].is_finite()
            && (0.0..=1.0).contains(&pos[0])
            && (0.0..=1.0).contains(&pos[1])
        {
            Some((pos[0] as f32, pos[1] as f32))
        } else {
            None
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

    /// Read-only access to the shared handle (same underlying `StreamControlHandle`).
    pub(crate) fn handle(&self) -> &StreamControlHandle {
        &self.handle
    }

    /// Session-local give-back ("交还控制") that preserves the user's in-memory
    /// control intent:
    /// `StreamControlHandle::suspend_mouse_control()` runs
    /// `change_mouse_mode(View, user_choice=false, ask=false)` — it does NOT touch
    /// `device_preferences.control_enabled`, does NOT `publish_device_preferences`,
    /// and never writes Android `prefs.rs` to disk. Also disarms trackpad cursor
    /// synthesis so no later policy tick switches back to `Local`/`Remote`.
    pub(crate) fn suspend_control_session(&self) -> bool {
        self.cursor_remote_active.store(false, Ordering::Release);
        self.handle.mouse().set_relative_mode(false);
        match self.handle.suspend_mouse_control() {
            Ok(()) => true,
            Err(error) => {
                log::warn!("control could not be suspended: {error:#}");
                false
            }
        }
    }

    /// One upstream restore attempt (`StreamControlHandle::restore_input_control`).
    /// Callers MUST gate this with `lifecycle_core::RestoreGate` and
    /// `RestoreEpochGate` (at most once per connection epoch, never while menus,
    /// annotation or IME transitions are active).
    pub(crate) fn restore_input_control_once(&self) -> bool {
        self.handle.restore_input_control().is_ok()
    }

    /// Live transport state from the shared viewer (`transport_connected`).
    pub(crate) fn handle_transport_connected(&self) -> bool {
        self.handle.transport_connected()
    }

    /// Whether the shared input channel is recovering from a transport loss.
    pub(crate) fn transport_recovering(&self) -> bool {
        self.handle.mouse().transport_recovering()
    }

    /// Raw `granted()` mapped to CONTROL capability (`None` until PERMISSIONS).
    pub(crate) fn control_granted_opt(&self) -> Option<bool> {
        self.handle.granted().map(|grants| {
            grants
                .iter()
                .any(|cap| cap == farwing_protocol::caps::CONTROL)
        })
    }

    pub(crate) fn mouse_mode(&self) -> MouseMode {
        self.handle.mouse().mode()
    }

    pub(crate) fn holds_turn(&self) -> bool {
        self.handle.participants().holds_control()
    }

    #[cfg(test)]
    pub(crate) fn device_control_enabled(&self) -> bool {
        self.handle.device_preferences().control_enabled
    }

    /// Active refusal notice (upstream keeps `remote_notice` for 3s).
    pub(crate) fn current_refusal(&self) -> Option<String> {
        match self.state() {
            State::Refused(why) if !why.trim().is_empty() => Some(why),
            _ => None,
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
        self.clear_keyboard_queue();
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

    /// Read-only status: a keyboard paste is currently in flight in the FIFO.
    /// Never sends Ctrl+V itself — `advance_keyboard_queue_at` drives all sends
    /// in strict serial order.
    #[allow(dead_code)]
    pub fn pasting(&self) -> bool {
        self.can_paste()
            && self
                .keyboard_queue
                .lock()
                .map(|q| q.paste.is_some())
                .unwrap_or(false)
    }

    /// Enqueue text into the serial keyboard FIFO. Pure printable ASCII (any
    /// length up to 4096 UTF-16 units) becomes HID `TextKeys` and never needs
    /// clipboard permission; non-ASCII becomes `PasteText` on the clipboard.
    pub(crate) fn enqueue_text(&self, text: &str) -> Result<(), crate::ime::KeyInputError> {
        self.check_key_enqueue_allowed()?;
        if let Some(error) = crate::ime::text_error(text) {
            return Err(error);
        }
        let cmd = if crate::keyboard::is_plain_ascii(text) {
            let strokes = crate::keyboard::strokes(text).unwrap_or_default();
            SendCmd::TextKeys(strokes.into())
        } else {
            SendCmd::PasteText(text.to_owned())
        };
        self.lock_queue().push(cmd)
    }

    /// Explicit Segment submission deduplicated by monotonically increasing
    /// per-editor sequence number; never touches Coalesce.
    pub(crate) fn enqueue_segment_text(
        &self,
        seq: u64,
        text: &str,
    ) -> Result<(), crate::ime::KeyInputError> {
        self.check_key_enqueue_allowed()?;
        if let Some(error) = crate::ime::text_error(text) {
            return Err(error);
        }
        let cmd = if crate::keyboard::is_plain_ascii(text) {
            SendCmd::TextKeys(crate::keyboard::strokes(text).unwrap_or_default().into())
        } else {
            SendCmd::PasteText(text.to_owned())
        };
        let mut q = self.lock_queue();
        if seq <= q.last_segment_seq {
            return Ok(()); // Duplicate delivery of an already accepted submit.
        }
        q.push(cmd)?;
        q.last_segment_seq = seq;
        Ok(())
    }

    /// Enqueue a single key tap behind all previously queued keyboard items.
    pub(crate) fn enqueue_tap(
        &self,
        usage: u32,
        modifiers: &[u32],
    ) -> Result<(), crate::ime::KeyInputError> {
        self.check_key_enqueue_allowed()?;
        self.lock_queue().push(SendCmd::KeyTap {
            usage,
            modifiers: modifiers.to_vec(),
        })
    }

    /// Physical-style transition: `down:false` pierces FIFO and input gates
    /// immediately; `down:true` joins the serial FIFO.
    pub(crate) fn enqueue_remote_key(
        &self,
        usage: u32,
        down: bool,
        repeat: bool,
    ) -> Result<(), crate::ime::KeyInputError> {
        if !down {
            self.physical_key(usage, false, false);
            return Ok(());
        }
        self.check_key_enqueue_allowed()?;
        self.lock_queue().push(SendCmd::RemoteKey {
            usage,
            down,
            repeat,
        })
    }

    fn check_key_enqueue_allowed(&self) -> Result<(), crate::ime::KeyInputError> {
        if self.input_blocked() {
            return Err(crate::ime::KeyInputError::Blocked);
        }
        if self.state() != State::Holding || !self.granted() {
            return Err(crate::ime::KeyInputError::NotHolding);
        }
        Ok(())
    }

    fn lock_queue(&self) -> std::sync::MutexGuard<'_, KeyboardQueue> {
        self.keyboard_queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Drop all unsent keyboard items and cancel any pending paste window.
    /// Called on every `release_remote_inputs` path (stop_input, overlay gate
    /// edge, focus loss, session close) and on editor mode switches.
    pub(crate) fn clear_keyboard_queue(&self) {
        {
            let mut q = self.lock_queue();
            q.last_segment_seq = 0;
            if !q.is_busy() {
                return;
            }
            q.fifo.clear();
            q.paste = None;
            q.bytes = 0;
            q.notice = None;
        }
        self.clipboard.cancel_paste();
    }

    #[allow(dead_code)]
    pub(crate) fn keyboard_queue_busy(&self) -> bool {
        self.lock_queue().is_busy()
    }

    #[allow(dead_code)]
    pub(crate) fn keyboard_queue_len(&self) -> usize {
        self.lock_queue().fifo.len()
    }

    pub(crate) fn keyboard_notice(&self) -> Option<String> {
        self.lock_queue().notice.clone()
    }

    pub(crate) fn keyboard_queue_full(&self) -> bool {
        self.lock_queue().fifo.len() >= KEY_QUEUE_MAX_ITEMS
    }

    /// Localized status for the editor bar: queue backlog and/or failure reason.
    pub(crate) fn keyboard_status_text(&self) -> String {
        let q = self.lock_queue();
        let count = q.fifo.len();
        let zh = matches!(
            farwing_client_core::i18n::language(),
            farwing_client_core::i18n::Language::ZhCn
        );
        match (count, &q.notice) {
            (0, None) => String::new(),
            (0, Some(n)) => n.clone(),
            (n, None) => {
                if zh {
                    format!("发送中 {n} 项")
                } else {
                    format!("Sending {n} item(s)")
                }
            }
            (n, Some(notice)) => {
                if zh {
                    format!("发送中 {n} 项 · {notice}")
                } else {
                    format!("Sending {n} item(s) · {notice}")
                }
            }
        }
    }

    /// Delay until the FIFO next needs a tick (`None` when completely idle).
    pub(crate) fn next_keyboard_delay(&self, now: Instant) -> Option<Duration> {
        let q = self.lock_queue();
        if let Some(p) = &q.paste {
            let at = p.settle_until.unwrap_or(p.due);
            return Some(
                at.saturating_duration_since(now)
                    .max(Duration::from_millis(1))
                    .min(Duration::from_millis(20)),
            );
        }
        if q.is_busy() {
            return Some(Duration::from_millis(16));
        }
        None
    }

    /// Advance the serial keyboard FIFO at caller-supplied clock `now`.
    ///
    /// Paste order is strict: `offer` -> wait until `paste_due_at` -> emit one
    /// Ctrl+V -> wait `KEY_PASTE_SETTLE` -> pop the paste from `fifo` -> only
    /// then process following items. On `input_blocked` or lost control/token,
    /// pending keyboard work is discarded (never leaked); key releases were
    /// already sent directly on `down:false`.
    pub(crate) fn advance_keyboard_queue_at(&self, now: Instant) {
        use crate::ime::KeyInputError as ErrKind;
        let mut cancel_paste_slot = false;
        {
            let mut q = self.lock_queue();
            if self.input_blocked() || self.state() != State::Holding || !self.granted() {
                if q.is_busy() {
                    q.fifo.clear();
                    q.paste = None;
                    q.bytes = 0;
                    cancel_paste_slot = true;
                }
            } else {
                loop {
                    if self.input_blocked() || self.state() != State::Holding || !self.granted() {
                        q.fifo.clear();
                        q.paste = None;
                        q.bytes = 0;
                        cancel_paste_slot = true;
                        break;
                    }

                    if q.paste.is_some() {
                        let (offer, due, settle_until, abort_at) = {
                            let p = q.paste.as_ref().expect("paste checked");
                            (p.offer, p.due, p.settle_until, p.abort_at)
                        };
                        if let Some(until) = settle_until {
                            if now < until {
                                break;
                            }
                            // Paste completed: pop head only now, after Ctrl+V + settle.
                            q.pop_front();
                            q.paste = None;
                            cancel_paste_slot = true;
                            continue;
                        }
                        if now >= abort_at {
                            q.fifo.clear();
                            q.bytes = 0;
                            q.paste = None;
                            q.notice = Some(ErrKind::PasteTimeout.text().to_owned());
                            cancel_paste_slot = true;
                            break;
                        }
                        if !self.can_paste() {
                            q.fifo.clear();
                            q.bytes = 0;
                            q.paste = None;
                            q.notice = Some(ErrKind::PasteUnavailable.text().to_owned());
                            cancel_paste_slot = true;
                            break;
                        }
                        if now >= due && self.clipboard.paste_due_at(offer, now) {
                            if self.try_tap_key(
                                crate::ui::keys::key(0x19),
                                &[crate::ui::keys::usage::CTRL_LEFT],
                            ) {
                                if let Some(p) = q.paste.as_mut() {
                                    p.settle_until = Some(now + KEY_PASTE_SETTLE);
                                }
                            }
                            // Never run following Backspace/Enter in the Ctrl+V call.
                            break;
                        }
                        break;
                    }

                    let Some(front) = q.fifo.front() else {
                        break;
                    };
                    match front {
                        SendCmd::PasteText(text) => {
                            if !self.can_paste() {
                                // No clipboard permission/sync on this link:
                                // cancel paste AND trailing keys (so a failed
                                // paste never turns into a blind Backspace).
                                q.fifo.clear();
                                q.bytes = 0;
                                q.paste = None;
                                q.notice = Some(ErrKind::PasteUnavailable.text().to_owned());
                                cancel_paste_slot = true;
                                break;
                            }
                            match self.clipboard.submit_paste_at(text, now) {
                                Ok(offer) => {
                                    q.paste = Some(ActivePaste {
                                        offer,
                                        due: now + crate::clipboard::PASTE_DELAY,
                                        settle_until: None,
                                        abort_at: now + KEY_PASTE_TIMEOUT,
                                    });
                                    break;
                                }
                                Err(_) => {
                                    q.fifo.clear();
                                    q.bytes = 0;
                                    q.paste = None;
                                    q.notice = Some(ErrKind::PasteFailed.text().to_owned());
                                    cancel_paste_slot = true;
                                    break;
                                }
                            }
                        }
                        SendCmd::TextKeys(_) => {
                            let mut batch = Vec::new();
                            let mut drained_front = false;
                            if let Some(SendCmd::TextKeys(s)) = q.fifo.front_mut() {
                                for _ in 0..KEY_STROKES_PER_TICK {
                                    match s.pop_front() {
                                        Some(item) => batch.push(item),
                                        None => break,
                                    }
                                }
                                drained_front = s.is_empty();
                            }
                            if drained_front {
                                q.pop_front();
                            }
                            for (usage, shift) in batch {
                                self.tap_key(
                                    usage,
                                    if shift {
                                        &[crate::ui::keys::usage::SHIFT_LEFT]
                                    } else {
                                        &[]
                                    },
                                );
                            }
                            // At most one batch per tick; next tick is scheduled by caller.
                            break;
                        }
                        SendCmd::KeyTap { .. } => {
                            let mut sent = false;
                            if let Some(SendCmd::KeyTap { usage, modifiers }) = q.fifo.front() {
                                sent = self.try_tap_key(*usage, modifiers);
                            }
                            if sent {
                                q.pop_front();
                                continue;
                            }
                            break;
                        }
                        SendCmd::RemoteKey { .. } => {
                            let (usage, down, repeat) = match q.fifo.front() {
                                Some(SendCmd::RemoteKey {
                                    usage,
                                    down,
                                    repeat,
                                }) => (*usage, *down, *repeat),
                                _ => break,
                            };
                            self.physical_key(usage, down, repeat);
                            q.pop_front();
                            continue;
                        }
                    }
                }
            }
        }
        if cancel_paste_slot {
            self.clipboard.cancel_paste();
        }
    }

    #[cfg(test)]
    pub(crate) fn active_paste_offer(&self) -> Option<u32> {
        self.lock_queue().paste.as_ref().map(|p| p.offer)
    }

    /// Route text into the unified serial keyboard FIFO (single send path).
    pub fn submit(&self, text: &str) -> Result<(), &'static str> {
        self.enqueue_text(text).map_err(|e| e.text())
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
        let _ = self.try_tap_key(usage, modifiers);
    }

    /// `tap_key` variant reporting whether every edge was accepted by the
    /// sender, so the keyboard FIFO only pops an item it actually emitted.
    pub(crate) fn try_tap_key(&self, usage: u32, modifiers: &[u32]) -> bool {
        if self.input_blocked() || self.state() != State::Holding || !self.granted() {
            return false;
        }
        let mouse = self.handle.mouse();
        if mouse.owner_holds_key(OWNER, usage) {
            return false;
        }
        let modifiers: Vec<u32> = modifiers
            .iter()
            .copied()
            .filter(|modifier| !mouse.owner_holds_key(OWNER, *modifier))
            .collect();
        let mut ok = true;
        for modifier in &modifiers {
            ok &= mouse.key(OWNER, *modifier, true);
        }
        ok &= mouse.key(OWNER, usage, true);
        ok &= mouse.key(OWNER, usage, false);
        for modifier in modifiers.iter().rev() {
            ok &= mouse.key(OWNER, *modifier, false);
        }
        ok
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
            Action::Key { usage, down: true } if allow_remote => {
                mouse.key(OWNER, usage, true);
            }
            Action::Key { usage, down: false } => {
                mouse.key(OWNER, usage, false);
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
    for action in local_unsent {
        if let crate::ui::gesture::Action::Key { usage, down: false } = *action {
            mouse.key(OWNER, usage, false);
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
        pub clipboard: crate::clipboard::Clipboard,
        pub outgoing: tokio::sync::mpsc::UnboundedReceiver<OutgoingControlMessage>,
        _replies: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    }

    impl Session {
        /// Real `StreamControlHandle` + `ControlChannel` holding `MouseMode::Local`,
        /// `control` grant and the control token (participant 11).
        pub fn new() -> Self {
            Self::with_clipboard(crate::clipboard::Clipboard::default())
        }

        /// Same real session with a caller-supplied `Clipboard` (for paste FIFO
        /// tests that drive a real clipboard exchange with an in-memory sender).
        pub fn with_clipboard(clipboard: crate::clipboard::Clipboard) -> Self {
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
            let channel = Arc::new(ControlChannel::new(handle.clone(), clipboard.clone()));
            let mut session = Self {
                handle,
                channel,
                mouse,
                host: WireHost::default(),
                clipboard,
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
                    zoom: 1.0,
                    smart_gestures: true,
                    two_finger_right: true,
                    haptics: false,
                    trackpad_sensitivity: 1.0,
                    trackpad_natural_scroll: false,
                    trackpad_accel: 1,
                    latched: &[],
                },
                &mut action,
                &mut tapped,
                Some(&mut app.gesture),
                Some(&mut app.trackpad),
                &[],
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
            assert!(app.notices.get_key("input-send").is_none());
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

        // 3) handle_back on viewer releases inputs and never disconnects; explicit
        //    leave-session entry disconnects after releasing everything on the wire.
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
                "Back in viewer never closes the session"
            );
            assert_eq!(
                app.last_back_action,
                Some(crate::back::BackAction::CancelUnconfirmedGesture),
                "active finger/gesture is cancelled before HUD layers"
            );
            assert!(app.control.is_some());
            assert!(app.video_texture.is_some());
            assert!(app.gesture.local_contacts_empty());
            assert!(app.latched.usages().is_empty());
            s.flush();
            assert_eq!(s.host.mask, 0, "Back layer released remote buttons");

            // Hold again, then explicit request_leave_session -> disconnect.
            hold_mouse_and_touch(&mut app, &mut s, &ctx, &texture, screen);
            app.request_leave_session(crate::back::LeaveTarget::Device, &ctx);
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

#[cfg(test)]
mod keyboard_fifo_tests {
    use super::test_support::Session;
    use super::*;
    use crate::ui::keys::{key, usage};
    use farwing_client_core::features::clipboard::Clipboard as Exchange;
    use farwing_client_core::features::clipboard::wire::{self, Body, Fetch};
    use farwing_client_core::features::stream_control::controller::handle::endpoints::Clipboard as ClipboardEndpoint;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicU32, Ordering as AtomicOrdering};

    /// Real `Session` + `ControlChannel` whose `Clipboard` exchange is active
    /// with an in-memory sender channel, so `offer`/`Fetch`/`respond_data` run
    /// the real backend without any network or sleeping.
    struct PasteRig {
        s: Session,
        exchange: Exchange,
        _sender_task: Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
        req_seq: AtomicU32,
    }

    impl PasteRig {
        fn new() -> Self {
            let cb = crate::clipboard::Clipboard::with_options(true, false);
            cb.set_sync_enabled(true);
            let exchange = cb.exchange().expect("clipboard exchange endpoint");
            let _sender_task: Pin<Box<dyn std::future::Future<Output = ()> + Send>> =
                Box::pin(exchange.sender(|_epoch, _frame| async move { Ok(()) }));
            exchange.policy(true, true, false);
            assert!(cb.can_paste(), "test clipboard exchange active and auto");
            let s = Session::with_clipboard(cb);
            assert_eq!(s.channel.state(), State::Holding);
            assert!(
                s.channel.can_paste(),
                "ControlChannel can_paste with active exchange"
            );
            Self {
                s,
                exchange,
                _sender_task,
                req_seq: AtomicU32::new(100),
            }
        }

        fn remote_fetch(&self, offer: u32) {
            let id = self.req_seq.fetch_add(1, AtomicOrdering::Relaxed) + 1;
            let body = Body::Fetch(Fetch {
                offer,
                format: Some(crate::clipboard_formats::text_format()),
                stream: 0,
            });
            for frame in wire::request(id, body) {
                self.exchange.receive(&frame).expect("receive fetch frame");
            }
        }
    }

    fn expected_tap_events(usage_to_send: u32) -> Vec<(u32, bool)> {
        vec![(usage_to_send, true), (usage_to_send, false)]
    }

    fn expected_ascii_events(text: &str) -> Vec<(u32, bool)> {
        let mut out = Vec::new();
        for (usage_to_send, shift) in crate::keyboard::strokes(text).unwrap() {
            if shift {
                out.push((usage::SHIFT_LEFT, true));
            }
            out.push((usage_to_send, true));
            out.push((usage_to_send, false));
            if shift {
                out.push((usage::SHIFT_LEFT, false));
            }
        }
        out
    }

    fn drive_until_idle(s: &mut Session, start: Instant) {
        let ch = s.channel.clone();
        for step in 0..64 {
            ch.advance_keyboard_queue_at(start + Duration::from_millis(step * 16));
            s.flush();
            if !ch.keyboard_queue_busy() {
                return;
            }
        }
        panic!("keyboard FIFO failed to drain within 64 ticks");
    }

    #[test]
    fn chinese_then_backspace_then_enter_strict_order_with_real_session() {
        let mut rig = PasteRig::new();
        let t0 = Instant::now();
        let ch = rig.s.channel.clone();
        ch.enqueue_text("中文").unwrap();
        ch.enqueue_tap(usage::BACKSPACE, &[]).unwrap();
        ch.enqueue_tap(usage::ENTER, &[]).unwrap();
        assert_eq!(ch.keyboard_queue_len(), 3);

        // Offer goes out at t0; nothing may hit the wire before the paste window.
        ch.advance_keyboard_queue_at(t0);
        rig.s.flush();
        assert!(rig.s.host.key_events.is_empty());
        assert_eq!(rig.s.clipboard.paste_offers_sent(), 1);
        assert!(ch.pasting());
        let offer = ch.active_paste_offer().expect("paste active");

        // Host fetches early at 20ms: confirmation observed, still no Ctrl+V yet.
        rig.remote_fetch(offer);
        assert!(rig.s.clipboard.paste_fetched_at(offer).is_some());
        ch.advance_keyboard_queue_at(t0 + Duration::from_millis(20));
        rig.s.flush();
        assert!(rig.s.host.key_events.is_empty());

        ch.advance_keyboard_queue_at(t0 + crate::clipboard::PASTE_DELAY - Duration::from_millis(1));
        rig.s.flush();
        assert!(rig.s.host.key_events.is_empty());

        // Paste window due: exactly one Ctrl+V (Ctrl down/V down/V up/Ctrl up),
        // and Backspace/Enter have NOT run; paste is not popped until settle ends.
        let v = key(0x19);
        let at_due = t0 + crate::clipboard::PASTE_DELAY;
        ch.advance_keyboard_queue_at(at_due);
        rig.s.flush();
        assert_eq!(
            rig.s.host.key_events,
            vec![
                (usage::CTRL_LEFT, true),
                (v, true),
                (v, false),
                (usage::CTRL_LEFT, false),
            ]
        );
        assert_eq!(ch.keyboard_queue_len(), 3);

        // Re-advancing during settle never re-sends Ctrl+V or re-offers text.
        ch.advance_keyboard_queue_at(at_due + Duration::from_millis(20));
        rig.s.flush();
        assert_eq!(rig.s.host.key_events.len(), 4);
        assert_eq!(rig.s.clipboard.paste_offers_sent(), 1);

        // After settle, paste pops and Backspace then Enter are emitted in order.
        ch.advance_keyboard_queue_at(at_due + KEY_PASTE_SETTLE);
        rig.s.flush();
        let mut expected = vec![
            (usage::CTRL_LEFT, true),
            (v, true),
            (v, false),
            (usage::CTRL_LEFT, false),
        ];
        expected.extend(expected_tap_events(usage::BACKSPACE));
        expected.extend(expected_tap_events(usage::ENTER));
        assert_eq!(rig.s.host.key_events, expected);
        assert!(!ch.keyboard_queue_busy());
        assert!(rig.s.host.keys.is_empty(), "no remote key left held");
        assert_eq!(
            rig.s.clipboard.paste_offers_sent(),
            1,
            "中文 offered once only"
        );

        // Further ticks emit nothing extra.
        ch.advance_keyboard_queue_at(at_due + Duration::from_secs(1));
        rig.s.flush();
        assert_eq!(rig.s.host.key_events.len(), expected.len());
    }

    #[test]
    fn coalesce_flush_before_key_orders_paste_before_backspace() {
        let mut rig = PasteRig::new();
        let t0 = Instant::now();
        let ch = rig.s.channel.clone();
        let mut coalesce = crate::ime::Coalesce::new();

        assert_eq!(coalesce.push("中", t0), None);
        assert_eq!(coalesce.push("文", t0 + Duration::from_millis(5)), None);
        if let Some(text) = coalesce.take() {
            ch.enqueue_text(&text).unwrap();
        }
        ch.enqueue_tap(usage::BACKSPACE, &[]).unwrap();
        assert_eq!(coalesce.pending(), "");

        drive_until_idle(&mut rig.s, t0);
        let v = key(0x19);
        let downs: Vec<u32> = rig
            .s
            .host
            .key_events
            .iter()
            .filter_map(|(u, d)| if *d { Some(*u) } else { None })
            .collect();
        assert_eq!(downs, vec![usage::CTRL_LEFT, v, usage::BACKSPACE]);
        assert!(rig.s.host.keys.is_empty());
    }

    #[test]
    fn no_clipboard_permission_paste_fails_cleanly_without_deadlock_or_leak() {
        let mut s = Session::new();
        assert!(!s.channel.can_paste());
        let t0 = Instant::now();
        s.channel.enqueue_text("中文").unwrap();
        s.channel.enqueue_tap(usage::BACKSPACE, &[]).unwrap();
        assert_eq!(s.channel.keyboard_queue_len(), 2);

        s.channel.advance_keyboard_queue_at(t0);
        s.flush();
        assert!(
            s.host.key_events.is_empty(),
            "neither Ctrl+V nor trailing Backspace leaks when can_paste is false"
        );
        assert!(!s.channel.keyboard_queue_busy(), "queue never stalls");
        assert_eq!(s.clipboard.paste_offers_sent(), 0);
        assert_eq!(
            s.channel.keyboard_notice(),
            Some(
                crate::ime::KeyInputError::PasteUnavailable
                    .text()
                    .to_owned()
            )
        );

        s.channel.enqueue_text("ab").unwrap();
        drive_until_idle(&mut s, t0 + Duration::from_secs(1));
        assert_eq!(s.host.key_events, expected_ascii_events("ab"));
    }

    #[test]
    fn paste_window_timeout_clears_queue_and_recovers() {
        let mut rig = PasteRig::new();
        let t0 = Instant::now();
        let ch = rig.s.channel.clone();
        ch.enqueue_text("中文").unwrap();
        ch.enqueue_tap(usage::BACKSPACE, &[]).unwrap();
        ch.advance_keyboard_queue_at(t0);
        assert_eq!(rig.s.clipboard.paste_offers_sent(), 1);

        rig.s.clipboard.cancel_paste();
        ch.advance_keyboard_queue_at(t0 + crate::clipboard::PASTE_DELAY);
        rig.s.flush();
        assert!(rig.s.host.key_events.is_empty());
        assert!(
            ch.keyboard_queue_busy(),
            "still waiting within timeout budget"
        );

        ch.advance_keyboard_queue_at(t0 + KEY_PASTE_TIMEOUT + Duration::from_millis(1));
        rig.s.flush();
        assert!(
            rig.s.host.key_events.is_empty(),
            "no late Ctrl+V/BS after timeout"
        );
        assert!(!ch.keyboard_queue_busy(), "timeout never deadlocks queue");
        assert_eq!(
            ch.keyboard_notice(),
            Some(crate::ime::KeyInputError::PasteTimeout.text().to_owned())
        );

        ch.enqueue_text("x").unwrap();
        drive_until_idle(
            &mut rig.s,
            t0 + KEY_PASTE_TIMEOUT + Duration::from_millis(2),
        );
        assert_eq!(
            rig.s.host.key_events,
            expected_ascii_events("x"),
            "only post-timeout ASCII types after recovery"
        );
    }

    #[test]
    fn input_blocked_fifo_drops_and_down_false_pierces() {
        let mut s = Session::new();
        let t0 = Instant::now();
        s.channel.enqueue_text("abc").unwrap();
        s.channel.enqueue_tap(usage::BACKSPACE, &[]).unwrap();

        s.channel.set_input_blocked(true);
        assert_eq!(s.channel.keyboard_queue_len(), 0, "block edge clears FIFO");
        s.channel
            .advance_keyboard_queue_at(t0 + Duration::from_secs(5));
        s.flush();
        assert!(s.host.key_events.is_empty());

        use crate::ime::KeyInputError as E;
        assert_eq!(s.channel.enqueue_text("abc"), Err(E::Blocked));
        assert_eq!(s.channel.enqueue_text("中文"), Err(E::Blocked));
        assert_eq!(s.channel.enqueue_tap(usage::ENTER, &[]), Err(E::Blocked));
        assert_eq!(s.channel.enqueue_segment_text(1, "abc"), Err(E::Blocked));
        assert_eq!(s.channel.keyboard_queue_len(), 0);

        let a = key(4);
        s.mouse.key(OWNER, a, true);
        s.flush();
        assert!(s.host.keys.contains(&a));
        s.channel.enqueue_remote_key(a, false, false).unwrap();
        s.flush();
        assert!(
            !s.host.keys.contains(&a),
            "down:false release pierces blocked FIFO"
        );

        s.channel.set_input_blocked(false);
        s.host.clear_edges();
        assert!(s.channel.enqueue_text("abc").is_ok());
        drive_until_idle(&mut s, t0);
        assert_eq!(s.host.key_events, expected_ascii_events("abc"));
    }

    #[test]
    fn long_ascii_password_hid_no_clipboard_and_limits_and_dedup() {
        let mut s = Session::new();
        assert!(!s.channel.can_paste(), "no clipboard permission");
        let t0 = Instant::now();
        let password = "A9x!".repeat(16); // 64 printable ASCII
        s.channel.enqueue_text(&password).unwrap();
        assert_eq!(s.clipboard.paste_offers_sent(), 0);
        drive_until_idle(&mut s, t0);
        assert_eq!(s.host.key_events, expected_ascii_events(&password));
        assert_eq!(s.clipboard.paste_offers_sent(), 0, "zero clipboard offers");

        use crate::ime::KeyInputError as E;
        assert_eq!(s.channel.enqueue_text(""), Err(E::Empty));
        assert_eq!(s.channel.enqueue_text("a\nb"), Err(E::ControlChar));
        assert_eq!(s.channel.enqueue_text(&"x".repeat(4097)), Err(E::TooLong));
        assert_eq!(s.channel.enqueue_text(&"😀".repeat(2049)), Err(E::TooLong));

        // Exactly 4096 UTF-16 code units of emoji is valid by limit; clear it
        // before advancing so no clipboard paste is needed in this ASCII test.
        assert_eq!(s.channel.enqueue_text(&"😀".repeat(2048)), Ok(()));
        s.channel.clear_keyboard_queue();
        assert!(!s.channel.keyboard_queue_busy());
        s.host.clear_edges();

        // Segment sequence dedup: duplicate seq never sends the same content twice.
        s.channel.enqueue_segment_text(1, "Pass9").unwrap();
        s.channel.enqueue_segment_text(1, "Pass9").unwrap();
        s.channel.enqueue_segment_text(2, "Next").unwrap();
        assert_eq!(s.channel.keyboard_queue_len(), 2);
        drive_until_idle(&mut s, t0);
        assert_eq!(s.host.key_events, expected_ascii_events("Pass9Next"));
    }

    #[test]
    fn segment_64_ascii_password_hid_no_clipboard_and_dedup() {
        let mut s = Session::new();
        assert!(!s.channel.can_paste(), "no clipboard permission");
        let t0 = Instant::now();
        let password = "S3g!".repeat(16); // 64 printable ASCII
        s.channel.enqueue_segment_text(7, &password).unwrap();
        assert_eq!(s.clipboard.paste_offers_sent(), 0);
        drive_until_idle(&mut s, t0);
        assert_eq!(s.host.key_events, expected_ascii_events(&password));
        assert_eq!(s.clipboard.paste_offers_sent(), 0, "zero clipboard offers");

        // Duplicate seq 7 must never re-send; seq 8 sends its own HID events.
        s.host.clear_edges();
        s.channel.enqueue_segment_text(7, &password).unwrap();
        s.channel.enqueue_segment_text(8, "Ab").unwrap();
        drive_until_idle(&mut s, t0 + Duration::from_secs(2));
        assert_eq!(s.host.key_events, expected_ascii_events("Ab"));
        assert_eq!(s.clipboard.paste_offers_sent(), 0);
    }

    #[test]
    fn clear_and_release_leave_no_cross_session_residue_and_reset_seq_floor() {
        let mut s = Session::new();
        let t0 = Instant::now();
        s.channel.enqueue_segment_text(1, "first").unwrap();
        drive_until_idle(&mut s, t0);
        s.host.clear_edges();

        s.channel.enqueue_text("stale").unwrap();
        s.channel.enqueue_tap(usage::ENTER, &[]).unwrap();
        s.channel.release_remote_inputs(&[]);
        assert!(!s.channel.keyboard_queue_busy());
        s.channel
            .advance_keyboard_queue_at(t0 + Duration::from_secs(60));
        s.flush();
        assert!(s.host.key_events.is_empty());

        // New Segment editor restarts seq at 1: floor was reset by clear.
        s.channel.enqueue_segment_text(1, "new").unwrap();
        drive_until_idle(&mut s, t0 + Duration::from_secs(61));
        assert_eq!(s.host.key_events, expected_ascii_events("new"));
    }

    #[test]
    fn forward_delete_and_numpad_enter_run_in_fifo_order() {
        let mut s = Session::new();
        let t0 = Instant::now();
        s.channel.enqueue_tap(usage::DELETE, &[]).unwrap(); // Forward Delete 0x07004c
        s.channel.enqueue_tap(key(0x58), &[]).unwrap(); // NUMPAD_ENTER HID 0x58
        drive_until_idle(&mut s, t0);
        let mut expected = expected_tap_events(usage::DELETE);
        expected.extend(expected_tap_events(key(0x58)));
        assert_eq!(s.host.key_events, expected);
        assert!(s.host.keys.is_empty());
    }

    #[test]
    fn segment_paste_keeps_order_when_remote_fetches_and_settles() {
        let mut rig = PasteRig::new();
        let t0 = Instant::now();
        let ch = rig.s.channel.clone();
        ch.enqueue_segment_text(1, "密码A")
            .unwrap_or_else(|e| panic!("enqueue: {e:?}"));
        // Non-ASCII with ASCII mixed -> PasteText via FIFO; subsequent explicit key follows.
        ch.enqueue_tap(usage::ESCAPE, &[]).unwrap();
        ch.advance_keyboard_queue_at(t0);
        let offer = ch.active_paste_offer().expect("paste offered");
        rig.remote_fetch(offer);
        assert!(rig.s.clipboard.paste_fetched_at(offer).is_some());

        // Complete after window + settle and confirm Escape came last.
        ch.advance_keyboard_queue_at(t0 + crate::clipboard::PASTE_DELAY);
        ch.advance_keyboard_queue_at(t0 + crate::clipboard::PASTE_DELAY + KEY_PASTE_SETTLE);
        rig.s.flush();
        let downs: Vec<u32> = rig
            .s
            .host
            .key_events
            .iter()
            .filter_map(|(u, d)| if *d { Some(*u) } else { None })
            .collect();
        assert_eq!(downs, vec![usage::CTRL_LEFT, key(0x19), usage::ESCAPE]);
        assert_eq!(rig.s.clipboard.paste_offers_sent(), 1);
        assert!(rig.s.host.keys.is_empty());
    }

    #[test]
    fn next_keyboard_delay_tracks_paste_window_and_idle() {
        let mut rig = PasteRig::new();
        let t0 = Instant::now();
        let ch = rig.s.channel.clone();
        assert_eq!(ch.next_keyboard_delay(t0), None);
        ch.enqueue_text("中文").unwrap();
        assert_eq!(ch.next_keyboard_delay(t0), Some(Duration::from_millis(16)));

        ch.advance_keyboard_queue_at(t0);
        assert_eq!(ch.next_keyboard_delay(t0), Some(Duration::from_millis(20)));
        ch.advance_keyboard_queue_at(t0 + crate::clipboard::PASTE_DELAY - Duration::from_millis(3));
        assert_eq!(
            ch.next_keyboard_delay(t0 + crate::clipboard::PASTE_DELAY - Duration::from_millis(3)),
            Some(Duration::from_millis(3))
        );

        ch.advance_keyboard_queue_at(t0 + crate::clipboard::PASTE_DELAY);
        let delay = ch
            .next_keyboard_delay(t0 + crate::clipboard::PASTE_DELAY)
            .unwrap();
        assert!(delay > Duration::ZERO && delay <= Duration::from_millis(20));
        ch.advance_keyboard_queue_at(t0 + crate::clipboard::PASTE_DELAY + KEY_PASTE_SETTLE);
        assert!(!ch.keyboard_queue_busy());
        assert_eq!(ch.next_keyboard_delay(t0 + Duration::from_secs(1)), None);
    }

    #[test]
    fn bounded_queue_enforces_item_cap_and_reports_sending_count() {
        let s = Session::new();
        let ch = &s.channel;
        for i in 0..KEY_QUEUE_MAX_ITEMS {
            ch.enqueue_tap(usage::BACKSPACE, &[])
                .unwrap_or_else(|e| panic!("item {i} fits: {e:?}"));
        }
        assert!(ch.keyboard_queue_full());
        assert_eq!(
            ch.enqueue_tap(usage::BACKSPACE, &[]),
            Err(crate::ime::KeyInputError::QueueFull)
        );
        let status = ch.keyboard_status_text();
        assert!(status.contains(&KEY_QUEUE_MAX_ITEMS.to_string()));
        assert!(ch.keyboard_queue_busy());

        ch.clear_keyboard_queue();
        assert!(!ch.keyboard_queue_busy());
        assert_eq!(ch.keyboard_status_text(), "");
        assert!(ch.enqueue_tap(usage::BACKSPACE, &[]).is_ok());
    }
}

#[cfg(test)]
mod w07_trackpad_send_tests {
    use super::*;
    use crate::control::test_support::{Session, active_mouse_input, drain, poll_next};
    use crate::ui::gesture::Action;
    use farwing_client_core::features::stream_control::wire;

    #[test]
    fn key_actions_obey_gate_pierce_release_and_stay_fifo_with_buttons() {
        let ctrl = crate::ui::keys::usage::CTRL_LEFT;
        let input = active_mouse_input();
        let ledger = AtomicU32::new(0);
        let chord = [
            Action::Key {
                usage: ctrl,
                down: true,
            },
            Action::Button {
                button: 1,
                down: true,
            },
            Action::Move { x: 0.4, y: 0.6 },
            Action::Button {
                button: 1,
                down: false,
            },
            Action::Key {
                usage: ctrl,
                down: false,
            },
        ];
        send_mouse_actions(&input, &ledger, true, 0, &chord);
        let mut tags = Vec::new();
        while let Some(queued) = poll_next(&input) {
            match queued.event {
                farwing_client_core::features::remote_input::InputEvent::Key { key, down } => {
                    let farwing_client_core::features::remote_input::KeyInput::Usage {
                        usage, ..
                    } = key
                    else {
                        panic!("usage")
                    };
                    assert_eq!(usage, ctrl);
                    tags.push(if down { "kd" } else { "ku" });
                }
                farwing_client_core::features::remote_input::InputEvent::Button {
                    down, ..
                } => {
                    tags.push(if down { "bd" } else { "bu" });
                }
                farwing_client_core::features::remote_input::InputEvent::Absolute { .. } => {
                    tags.push("mv")
                }
                other => panic!("unexpected {other:?}"),
            }
            input.complete(&queued, Ok(()));
        }
        assert_eq!(
            tags,
            ["kd", "bd", "mv", "bu", "ku"],
            "strict FIFO chord order (or move before edge, never after click)"
        );

        // Blocked gate drops downs, lets ups through.
        send_mouse_actions(&input, &ledger, false, 0, &chord);
        while let Some(queued) = poll_next(&input) {
            if let farwing_client_core::features::remote_input::InputEvent::Button {
                down, ..
            } = queued.event
            {
                assert!(!down, "blocked button down never queued");
            }
            input.complete(&queued, Ok(()));
        }

        // Unsent Key release in release_remote_inputs_to pairs held modifiers before pause.
        input.key(1, ctrl, true);
        release_remote_inputs_to(
            &input,
            &ledger,
            &[Action::Key {
                usage: ctrl,
                down: false,
            }],
        );
        let mut host = crate::control::test_support::WireHost::default();
        drain(&input, &mut host);
        assert!(
            host.keys.is_empty(),
            "no orphaned modifier key after release"
        );
    }

    #[test]
    fn cursor_policy_enables_capture_without_relative_and_restores_local() {
        let mut s = Session::new();
        // Force held cursor=false so cursor=true becomes a real delta request.
        let st = farwing_protocol::session::StreamSettings {
            cursor: false,
            ..crate::prefs::default_stream()
        };
        let opts = farwing_protocol::session::ConnectOptions {
            stream: Some(st),
            ..Default::default()
        };
        s.handle.set_offer(&opts);
        s.flush();

        let mut saw_cursor_true = false;
        s.channel.sync_trackpad_cursor_policy(true);
        // Drain outgoing control messages, recording StreamRequest.cursor, then ack via flush pattern.
        while let Ok(msg) = s.outgoing.try_recv() {
            if let Ok(Some(received)) = wire::decode(&msg.payload) {
                if let Some(wire::SessionBody::StreamRequest(req)) = &received.body
                    && req.cursor == Some(true)
                {
                    saw_cursor_true = true;
                }
                if !received.response && received.request_id != 0 {
                    s.handle
                        .handle_protocol_message(&wire::answer(received.request_id, Ok(())))
                        .unwrap();
                }
            }
        }
        s.flush();
        s.channel.sync_trackpad_cursor_policy(true); // idempotent
        assert!(
            saw_cursor_true,
            "trackpad policy requested StreamRequest.cursor=true"
        );
        assert!(
            !s.handle.snapshot().cursor_pending,
            "cursor request acknowledged"
        );
        assert_eq!(s.mouse.mode(), MouseMode::Remote);
        assert!(
            !s.mouse.relative_mode(),
            "relative disabled so absolute works"
        );
        assert_eq!(s.channel.state(), State::Holding);

        let before = s.host.moves;
        s.channel.send_actions(&[Action::Move { x: 0.3, y: 0.7 }]);
        drain(&s.mouse, &mut s.host);
        assert!(
            s.host.moves > before,
            "absolute move delivered while Remote+relative=false"
        );

        s.handle.poll_timeouts();
        s.channel.sync_trackpad_cursor_policy(true);
        assert_eq!(s.mouse.mode(), MouseMode::Remote);
        assert!(!s.mouse.relative_mode());

        s.channel.sync_trackpad_cursor_policy(false);
        s.flush();
        assert_eq!(s.mouse.mode(), MouseMode::Local);
        assert!(!s.mouse.relative_mode());
        s.channel.sync_trackpad_cursor_policy(false); // idempotent
    }
}
