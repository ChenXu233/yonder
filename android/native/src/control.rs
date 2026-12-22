//! The phone's mapping of touch, keys and buttons onto the shared controller.
//!
//! The control token and its refusals, permission grants, the participant list,
//! which keys and buttons are held, their heartbeats and the release a lost
//! session owes the host all live in `farwing_client_core`: `StreamControlHandle`
//! decides who may control and `RemoteInput` sends the input. This module only
//! asks for the token, translates the phone's gestures and key bar into it, and
//! says in the interface's words what the shared state means.

use farwing_client_core::features::remote_input::MouseMode;
use farwing_client_core::features::stream_control::controller::handle::StreamControlHandle;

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
}

impl ControlChannel {
    pub fn new(handle: StreamControlHandle, clipboard: crate::clipboard::Clipboard) -> Self {
        Self {
            handle,
            clipboard,
            viewed_screen: std::sync::atomic::AtomicI32::new(-1),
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
        self.handle.mouse().pause_owner(OWNER);
    }

    /// The shared clipboard exchange is running and allowed to sync: the
    /// host negotiated it and this viewer holds control.
    pub fn can_paste(&self) -> bool {
        self.state() == State::Holding && self.clipboard.can_paste()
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
        if self.state() != State::Holding {
            return Err("没有键鼠控制权");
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
        if self.state() != State::Holding {
            return;
        }
        let mouse = self.handle.mouse();
        let pressed = mouse.owner_holds_key(OWNER, usage);
        if down {
            if repeat != pressed {
                return;
            }
        } else if !pressed {
            return;
        }
        mouse.key(OWNER, usage, down);
    }

    /// One gesture's worth of actions, as input the shared sender delivers.
    pub fn send_actions(&self, actions: &[crate::ui::gesture::Action]) {
        if self.state() != State::Holding {
            return;
        }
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
        for action in actions {
            match *action {
                crate::ui::gesture::Action::Move { x, y } => {
                    mouse.absolute(OWNER, screen, wire_unit(x), wire_unit(y))
                }
                crate::ui::gesture::Action::Button { button, down } => {
                    mouse.button(OWNER, button, down)
                }
                crate::ui::gesture::Action::Wheel { dx, dy } => mouse.wheel(OWNER, dx, dy),
            }
        }
    }

    /// A key from the key bar, with `modifiers` held around it.
    pub fn tap_key(&self, usage: u32, modifiers: &[u32]) {
        if self.state() != State::Holding {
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

fn wire_unit(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(0.0, 0.999_999)
    } else {
        0.5
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn edge_coordinates_stay_inside_the_open_unit_interval() {
        assert_eq!(super::wire_unit(1.0), 0.999_999);
        assert_eq!(super::wire_unit(-0.5), 0.0);
        assert_eq!(super::wire_unit(f64::NAN), 0.5);
    }
}
