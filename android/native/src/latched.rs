//! Modifiers that stay down until they are used, so a chord fits a phone.
//!
//! A desktop shortcut is a chord: Alt+Tab, Ctrl+Shift+Esc, Win+D. A finger
//! cannot hold Ctrl on one side of the screen and tap Tab on the other while a
//! remote picture scrolls under it, so the modifier chips latch instead: tap
//! Ctrl, tap Tab, and the host sees Ctrl+Tab; the latch clears itself the
//! moment it has been used.
//!
//! The latch is also what the key bar paints its chips from, so it lives here
//! where it can be checked without a device.

use crate::ui::keys::usage;

/// The modifiers a chord is built from, in the order the bar shows them.
pub const ORDER: [u32; 4] = [
    usage::CTRL_LEFT,
    usage::ALT_LEFT,
    usage::SHIFT_LEFT,
    usage::META_LEFT,
];

#[derive(Clone, Debug, Default)]
pub struct Latched {
    /// Latched modifiers, in the order they were tapped.
    held: Vec<u32>,
}

impl Latched {
    /// Whether `usage` is one of the modifiers that can latch.
    pub fn is_modifier(usage: u32) -> bool {
        ORDER.contains(&usage)
    }

    /// Latches the modifier on, or lets it go.
    pub fn toggle(&mut self, usage: u32) {
        if !Self::is_modifier(usage) {
            return;
        }
        if let Some(index) = self.held.iter().position(|held| *held == usage) {
            self.held.remove(index);
        } else {
            self.held.push(usage);
        }
    }

    pub fn is_held(&self, usage: u32) -> bool {
        self.held.contains(&usage)
    }

    /// The modifiers to hold around the next key, in the order they were
    /// latched, and then forget: they were for that one key.
    pub fn take(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.held)
    }

    /// What the next key would be sent with, without using it up (for
    /// drawing).
    pub fn usages(&self) -> Vec<u32> {
        self.held.clone()
    }

    pub fn clear(&mut self) {
        self.held.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A modifier goes on and off, and the order it was tapped in is the order
    /// it is held in.
    #[test]
    fn modifiers_latch_and_unlatch() {
        let mut latched = Latched::default();
        latched.toggle(usage::CTRL_LEFT);
        latched.toggle(usage::SHIFT_LEFT);
        assert_eq!(latched.usages(), [usage::CTRL_LEFT, usage::SHIFT_LEFT]);
        assert!(latched.is_held(usage::CTRL_LEFT));
        latched.toggle(usage::CTRL_LEFT);
        assert_eq!(latched.usages(), [usage::SHIFT_LEFT]);
        // Asking for the chord does not spend it; sending it does.
        assert_eq!(latched.usages(), [usage::SHIFT_LEFT]);
        assert_eq!(latched.take(), [usage::SHIFT_LEFT]);
        assert!(latched.usages().is_empty());
    }

    /// A key that is not a modifier never latches: there is no such thing as
    /// a held Tab.
    #[test]
    fn only_modifiers_latch() {
        let mut latched = Latched::default();
        latched.toggle(usage::TAB);
        assert!(latched.usages().is_empty());
    }

    /// The latch clears on its own after a key, so a stray Ctrl does not turn
    /// every later tap into a shortcut.
    #[test]
    fn the_latch_clears_after_one_key() {
        let mut latched = Latched::default();
        latched.toggle(usage::ALT_LEFT);
        let chord = latched.take();
        assert_eq!(chord, [usage::ALT_LEFT]);
        assert!(latched.usages().is_empty());
    }
}
