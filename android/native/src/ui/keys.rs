//! The keys the viewer's bar offers, as HID usages.
//!
//! Without a hardware keyboard the remote desktop is full of moments that
//! need one: Esc to leave full screen, Tab to move fields, Win to reach the
//! start menu, the arrows to walk a list. The bar sends those as single taps,
//! and the modifier chips latch on so a chord can be built out of taps —
//! Alt, then Tab, is Alt+Tab.
//!
//! Free text goes through the Android editor, not these shortcut chips.
//!
//! Usages are `(page << 16) | id` from the HID keyboard page, the same numbers
//! the desktop's key table and the browser's controller use.

/// Keyboard HID usages live on page 0x07.
pub const KEYBOARD_PAGE: u32 = 0x07;

/// A keyboard usage: `(0x07 << 16) | id`.
pub const fn key(id: u32) -> u32 {
    (KEYBOARD_PAGE << 16) | id
}

pub mod usage {
    use super::key;

    pub const CTRL_LEFT: u32 = key(0xe0);
    pub const SHIFT_LEFT: u32 = key(0xe1);
    pub const ALT_LEFT: u32 = key(0xe2);
    pub const META_LEFT: u32 = key(0xe3);
    pub const ESCAPE: u32 = key(0x29);
    pub const TAB: u32 = key(0x2b);
    pub const BACKSPACE: u32 = key(0x2a);
    pub const ENTER: u32 = key(0x28);
    pub const SPACE: u32 = key(0x2c);
    pub const DELETE: u32 = key(0x4c);
    pub const HOME: u32 = key(0x4a);
    pub const END: u32 = key(0x4d);
    pub const PAGE_UP: u32 = key(0x4b);
    pub const PAGE_DOWN: u32 = key(0x4e);
    pub const ARROW_UP: u32 = key(0x52);
    pub const ARROW_DOWN: u32 = key(0x51);
    pub const ARROW_LEFT: u32 = key(0x50);
    pub const ARROW_RIGHT: u32 = key(0x4f);
    pub const PRINT_SCREEN: u32 = key(0x46);
    pub const F4: u32 = key(0x3d);
    /// The application key, which opens a context menu.
    pub const CONTEXT_MENU: u32 = key(0x65);
}

/// One chip of the bar: the word on it, and what it sends.
pub struct Chip {
    pub label: &'static str,
    pub usage: u32,
}

const fn plain(label: &'static str, usage: u32) -> Chip {
    Chip { label, usage }
}

/// The bar, in reading order. Esc first: it is the one key a phone user reaches
/// for most, to leave a full-screen window on the host.
fn build_bar(_lang: crate::i18n::Lang) -> Vec<Chip> {
    vec![
        plain("Esc", usage::ESCAPE),
        plain("Tab", usage::TAB),
        plain("←", usage::ARROW_LEFT),
        plain("↑", usage::ARROW_UP),
        plain("↓", usage::ARROW_DOWN),
        plain("→", usage::ARROW_RIGHT),
        plain(
            crate::i18n::viewer::viewer_t(crate::i18n::lang()).key_enter,
            usage::ENTER,
        ),
        plain(
            crate::i18n::viewer::viewer_t(crate::i18n::lang()).key_backspace,
            usage::BACKSPACE,
        ),
        plain("Del", usage::DELETE),
        plain("PrtSc", usage::PRINT_SCREEN),
        plain(
            crate::i18n::viewer::viewer_t(crate::i18n::lang()).key_context_menu,
            usage::CONTEXT_MENU,
        ),
    ]
}

/// Reading-order key chips (cached per language; labels come from `i18n` tables).
pub fn bar_chips() -> &'static [Chip] {
    static ZH: std::sync::OnceLock<Vec<Chip>> = std::sync::OnceLock::new();
    static EN: std::sync::OnceLock<Vec<Chip>> = std::sync::OnceLock::new();
    let cell = if crate::i18n::lang().is_zh() {
        &ZH
    } else {
        &EN
    };
    cell.get_or_init(|| build_bar(crate::i18n::lang()))
        .as_slice()
}

/// The modifier chips: they latch, so a chord is built out of taps. The order
/// is the shape of the row, left to right, as a keyboard has it.
pub const MODIFIERS: &[Chip] = &[
    plain("Ctrl", usage::CTRL_LEFT),
    plain("Alt", usage::ALT_LEFT),
    plain("Shift", usage::SHIFT_LEFT),
    plain("Win", usage::META_LEFT),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Every chip says something and sends a key of the keyboard page.
    #[test]
    fn every_chip_has_a_word_and_a_key() {
        for chip in bar_chips().iter().chain(MODIFIERS) {
            assert!(!chip.label.is_empty());
            assert_eq!(chip.usage >> 16, KEYBOARD_PAGE, "{}", chip.label);
        }
    }

    /// Two chips never send the same key: the bar is a keypad, not a menu.
    #[test]
    fn no_two_chips_send_the_same_key() {
        let mut usages: Vec<_> = bar_chips()
            .iter()
            .chain(MODIFIERS)
            .map(|chip| chip.usage)
            .collect();
        let count = usages.len();
        usages.sort_unstable();
        usages.dedup();
        assert_eq!(usages.len(), count);
    }

    /// The latching modifiers are the four a desktop shortcut is built from.
    #[test]
    fn the_modifiers_are_the_four_a_shortcut_needs() {
        let usages: Vec<_> = MODIFIERS.iter().map(|chip| chip.usage).collect();
        assert_eq!(
            usages,
            [
                usage::CTRL_LEFT,
                usage::ALT_LEFT,
                usage::SHIFT_LEFT,
                usage::META_LEFT
            ]
        );
    }
}
