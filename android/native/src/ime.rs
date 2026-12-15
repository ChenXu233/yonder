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

/// How long the direct style waits for the next character before it sends the
/// ones it has. Short enough that a pause in typing feels like typing, long
/// enough that a fast typist's sentence leaves as one string instead of one
/// clipboard round-trip per word.
pub const COALESCE: std::time::Duration = std::time::Duration::from_millis(60);

/// Text the direct style has taken from the keyboard but not sent yet.
///
/// A character that is a plain US-layout key needs no waiting: it is one key
/// press on the host and goes out at once. A character that is not — a Chinese
/// word, an emoji, a capital beyond the keyboard's reach — reaches the host as
/// a clipboard paste, and a paste per character would be a paste per keystroke:
/// the remote screen would stutter and its clipboard would churn. Holding a
/// moment turns a word into one paste.
#[derive(Clone, Debug, Default)]
pub struct Coalesce {
    pending: String,
    since: Option<std::time::Instant>,
}

impl Coalesce {
    pub fn new() -> Self {
        Self::default()
    }

    /// A string the keyboard committed. A plain string goes out at once;
    /// anything else joins what is already waiting.
    pub fn push(&mut self, text: &str, now: std::time::Instant) -> Option<String> {
        if text.is_empty() {
            return None;
        }
        if self.pending.is_empty() && crate::keyboard::strokes(text).is_some() {
            return Some(text.to_owned());
        }
        if self.pending.is_empty() {
            self.since = Some(now);
        }
        self.pending.push_str(text);
        None
    }

    /// The string to send once the keyboard has been quiet for [`COALESCE`],
    /// or `None` when nothing is waiting or the keyboard is still going.
    pub fn due(&mut self, now: std::time::Instant) -> Option<String> {
        let since = self.since?;
        if now.duration_since(since) < COALESCE {
            return None;
        }
        self.take()
    }

    /// Whatever is waiting, now: the keyboard was dismissed, or the session
    /// ended. Never leave text the user typed unsent.
    pub fn take(&mut self) -> Option<String> {
        self.since = None;
        (!self.pending.is_empty()).then(|| std::mem::take(&mut self.pending))
    }

    /// What is waiting, for a caller that must say so.
    pub fn pending(&self) -> &str {
        &self.pending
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

    /// A plain ASCII string goes out at once: on the host it is one key press
    /// per character, not a paste.
    #[test]
    fn a_plain_string_is_sent_without_waiting() {
        let now = std::time::Instant::now();
        let mut coalesce = Coalesce::new();
        assert_eq!(coalesce.push("a", now), Some("a".to_owned()));
        assert_eq!(coalesce.push("hello", now), Some("hello".to_owned()));
        assert_eq!(coalesce.pending(), "");
        assert_eq!(coalesce.due(now), None);
    }

    /// A character the host can only take as a paste waits for the rest of the
    /// word, so a Chinese sentence is one paste instead of one per character.
    #[test]
    fn text_that_needs_a_paste_leaves_as_one_string() {
        let now = std::time::Instant::now();
        let mut coalesce = Coalesce::new();
        assert_eq!(coalesce.push("中", now), None);
        assert_eq!(
            coalesce.push("文", now + std::time::Duration::from_millis(10)),
            None
        );
        assert_eq!(
            coalesce.due(now + std::time::Duration::from_millis(30)),
            None
        );
        assert_eq!(
            coalesce.due(now + COALESCE),
            Some("中文".to_owned()),
            "a word leaves as one string, once the keyboard is quiet"
        );
        assert_eq!(coalesce.pending(), "");
        assert_eq!(coalesce.due(now + COALESCE * 2), None);
    }

    /// A string that mixes the two waits: half a paste and half a keystroke
    /// would be worse than either.
    #[test]
    fn a_mixed_string_waits_as_a_whole() {
        let now = std::time::Instant::now();
        let mut coalesce = Coalesce::new();
        assert_eq!(coalesce.push("a", now), Some("a".to_owned()));
        assert_eq!(coalesce.push("中文", now), None);
        assert_eq!(coalesce.due(now + COALESCE), Some("中文".to_owned()));
    }

    /// Text the user typed is never dropped: a dismissed keyboard or a closed
    /// session sends what is waiting.
    #[test]
    fn what_is_waiting_is_sent_when_the_keyboard_goes_away() {
        let now = std::time::Instant::now();
        let mut coalesce = Coalesce::new();
        assert_eq!(coalesce.push("中文", now), None);
        assert_eq!(coalesce.take(), Some("中文".to_owned()));
        assert_eq!(coalesce.take(), None);
        assert_eq!(coalesce.pending(), "");
    }
}
