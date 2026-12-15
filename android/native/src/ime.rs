//! The two ways the phone's keyboard gets text to the host.
//!
//! 直输 keeps the keyboard connected to the remote caret: what the input
//! method commits is typed there, character by character, the way a remote
//! console does it. No field of the phone's own stands in between, which is
//! what makes typing feel like typing.
//!
//! 整段输入 collects a string in a field and sends it whole. It is the safe
//! way to type something that must not appear on the remote screen a key at a
//! time — a password, most of all — and the only way to send text the host
//! can take as one paste.
//!
//! The choice is a habit, not a per-session setting, so it is remembered with
//! the trackpad preference. Both go through the same channel; the difference
//! is only how much of the string is held back before it is sent.

pub use crate::ui::panels::Typing;

/// What the controller does with one message from the Android editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chunk {
    /// A draft was dismissed without sending anything.
    Closed,
    /// Text the host should receive.
    Text(String),
    /// One backspace, for a keyboard whose own delete key was pressed.
    Backspace,
    /// One enter, for a keyboard whose own return key was pressed.
    Enter,
}

/// The Android editor speaks in a small alphabet: an empty string is a
/// dismissal, U+0008 is a delete, U+000A is an enter, anything else is the
/// text itself. The direct style sends single characters, so those stop being
/// special there — whatever the keyboard committed is what the host is
/// typing.
pub fn chunk(message: &str, direct: bool) -> Chunk {
    if message.is_empty() {
        return Chunk::Closed;
    }
    if direct {
        return Chunk::Text(message.to_owned());
    }
    match message {
        "\u{8}" => Chunk::Backspace,
        "\n" => Chunk::Enter,
        text => Chunk::Text(text.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dismissal is a dismissal in either style: nothing is typed on the way
    /// out.
    #[test]
    fn a_dismissed_editor_sends_nothing() {
        assert_eq!(chunk("", false), Chunk::Closed);
        assert_eq!(chunk("", true), Chunk::Closed);
    }

    /// In the segment style the three words the buttons say are not text:
    /// 退格 deletes, 回车 returns, and everything else is what the user wrote.
    #[test]
    fn the_segment_style_reads_the_buttons_as_keys() {
        assert_eq!(chunk("\u{8}", false), Chunk::Backspace);
        assert_eq!(chunk("\n", false), Chunk::Enter);
        assert_eq!(chunk("hello", false), Chunk::Text("hello".to_owned()));
        assert_eq!(chunk("中文", false), Chunk::Text("中文".to_owned()));
    }

    /// In the direct style a newline is a newline the keyboard made, not a
    /// button: it is text, so the host sees the character the user typed.
    #[test]
    fn the_direct_style_takes_what_the_keyboard_committed_as_it_is() {
        assert_eq!(chunk("\n", true), Chunk::Text("\n".to_owned()));
        assert_eq!(chunk("\u{8}", true), Chunk::Text("\u{8}".to_owned()));
        assert_eq!(chunk("a", true), Chunk::Text("a".to_owned()));
    }
}
