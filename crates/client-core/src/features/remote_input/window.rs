//! Local viewer input policy. No event from this module is a remote HID event.
use super::MouseMode;
use crate::features::viewer_shortcuts::{Action, Runtime};

#[derive(Clone, Copy, Debug)]
pub enum Event {
    Modifiers(u8),
    Press(KeyPress),
    FocusLost,
    Occluded,
}

/// The application reports the physical Escape key separately from the layout-specific key number.
#[derive(Clone, Copy, Debug, Default)]
pub struct KeyPress {
    pub escape: bool,
    pub dragging: bool,
    pub repeat: bool,
    pub synthetic: bool,
    pub focused: bool,
    pub own_message: bool,
    pub accepts_host_input: bool,
    pub editing: bool,
    pub suspended: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dispatch {
    Pass,
    CancelDrag,
    Shortcut(Action),
    ConsumeRepeat,
    /// Both cases release held input. Only a blur terminates the drag and text ownership.
    Release {
        lost_focus: bool,
    },
}

#[derive(Default)]
pub struct WindowInput {
    modifiers: u8,
    mode: MouseMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeChange {
    None,
    EnterControl,
    LeaveControl,
}

impl WindowInput {
    pub fn event(
        &mut self,
        event: Event,
        shortcuts: &Runtime,
        key: impl FnOnce() -> Option<u16>,
    ) -> Dispatch {
        match event {
            Event::Modifiers(modifiers) => self.modifiers = modifiers,
            Event::FocusLost => {
                self.modifiers = 0;
                return Dispatch::Release { lost_focus: true };
            }
            Event::Occluded => return Dispatch::Release { lost_focus: false },
            Event::Press(press) => {
                // Local Escape cancels a drag before shortcut or text routing.
                if press.escape && press.dragging {
                    return Dispatch::CancelDrag;
                }
                if !press.synthetic
                    && press.focused
                    && (!press.own_message || press.accepts_host_input)
                    && !press.editing
                    && !press.suspended
                    && let Some(action) =
                        key().and_then(|key| shortcuts.match_key(key, self.modifiers))
                {
                    return if press.repeat {
                        Dispatch::ConsumeRepeat
                    } else {
                        Dispatch::Shortcut(action)
                    };
                }
            }
        }
        Dispatch::Pass
    }

    pub fn mode_changed(&mut self, mode: MouseMode) -> ModeChange {
        let old = std::mem::replace(&mut self.mode, mode);
        if old == mode {
            ModeChange::None
        } else if mode == MouseMode::View {
            ModeChange::LeaveControl
        } else {
            ModeChange::EnterControl
        }
    }
}

/// Whether the picture is a valid drop target and can own the keyboard and pointer.
/// A target can receive a drag from another application before it takes focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputAccess {
    Blocked,
    DragOnly,
    Attentive,
}

impl InputAccess {
    pub fn resolve(
        covered: bool,
        minimized: bool,
        focused: bool,
        popup: bool,
        editing: bool,
    ) -> Self {
        if covered || minimized {
            Self::Blocked
        } else if !focused || popup || editing {
            Self::DragOnly
        } else {
            Self::Attentive
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::viewer_shortcuts::{key_code, modifiers};

    #[test]
    fn shortcuts_observe_local_ownership_and_never_repeat() {
        let keys = Runtime::new(|_| Ok(()));
        let mut window = WindowInput::default();
        let key = || key_code("F");
        window.event(
            Event::Modifiers(modifiers(true, true, true, false)),
            &keys,
            key,
        );
        let press = KeyPress {
            focused: true,
            ..Default::default()
        };
        let fullscreen = Dispatch::Shortcut(Action::Fullscreen);
        assert_eq!(window.event(Event::Press(press), &keys, key), fullscreen);
        assert_eq!(
            window.event(
                Event::Press(KeyPress {
                    repeat: true,
                    ..press
                }),
                &keys,
                key
            ),
            Dispatch::ConsumeRepeat
        );
        for blocked in [
            KeyPress {
                synthetic: true,
                ..press
            },
            KeyPress {
                focused: false,
                ..press
            },
            KeyPress {
                editing: true,
                ..press
            },
            KeyPress {
                suspended: true,
                ..press
            },
            KeyPress {
                own_message: true,
                ..press
            },
        ] {
            assert_eq!(
                window.event(Event::Press(blocked), &keys, || panic!("ineligible key")),
                Dispatch::Pass
            );
        }
        let accepted = KeyPress {
            own_message: true,
            accepts_host_input: true,
            ..press
        };
        assert_eq!(window.event(Event::Press(accepted), &keys, key), fullscreen);
        let escape = KeyPress {
            escape: true,
            dragging: true,
            editing: true,
            ..press
        };
        assert_eq!(
            window.event(Event::Press(escape), &keys, || None),
            Dispatch::CancelDrag
        );
        assert_eq!(
            window.event(Event::Occluded, &keys, key),
            Dispatch::Release { lost_focus: false }
        );
        assert_eq!(window.event(Event::Press(press), &keys, key), fullscreen);
        assert_eq!(
            window.event(Event::FocusLost, &keys, key),
            Dispatch::Release { lost_focus: true }
        );
        assert_eq!(
            window.event(Event::Press(press), &keys, key),
            Dispatch::Pass
        );
    }

    #[test]
    fn the_picture_can_accept_a_drag_before_it_owns_input() {
        use InputAccess::*;
        assert_eq!(
            InputAccess::resolve(false, false, false, false, false),
            DragOnly
        );
        assert_eq!(
            InputAccess::resolve(false, false, true, true, false),
            DragOnly
        );
        assert_eq!(
            InputAccess::resolve(false, false, true, false, true),
            DragOnly
        );
        assert_eq!(
            InputAccess::resolve(false, false, true, false, false),
            Attentive
        );
        assert_eq!(
            InputAccess::resolve(true, false, true, false, false),
            Blocked
        );
        assert_eq!(
            InputAccess::resolve(false, true, true, false, false),
            Blocked
        );
    }

    #[test]
    fn changing_control_modes_also_closes_the_menu() {
        let mut window = WindowInput::default();
        assert_eq!(window.mode_changed(MouseMode::View), ModeChange::None);
        assert_eq!(
            window.mode_changed(MouseMode::Smart),
            ModeChange::EnterControl
        );
        assert_eq!(
            window.mode_changed(MouseMode::Remote),
            ModeChange::EnterControl
        );
        assert_eq!(window.mode_changed(MouseMode::Remote), ModeChange::None);
        assert_eq!(
            window.mode_changed(MouseMode::View),
            ModeChange::LeaveControl
        );
    }
}
