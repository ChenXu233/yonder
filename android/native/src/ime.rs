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

use farwing_client_core::i18n::{Language, language};
use std::time::{Duration, Instant};

/// Maximum UTF-16 code units in one submitted text (Segment or Direct commit).
pub const MAX_TEXT_UTF16: usize = 4096;

/// Why a keyboard text or key command was not accepted into the send queue.
/// Business logic matches on this enum, never on translated text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyInputError {
    Empty,
    TooLong,
    ControlChar,
    Blocked,
    NotHolding,
    QueueFull,
    PasteUnavailable,
    PasteFailed,
    PasteTimeout,
}

impl KeyInputError {
    pub(crate) fn text(self) -> &'static str {
        self.text_for(language())
    }

    pub(crate) fn text_for(self, lang: Language) -> &'static str {
        let zh = matches!(lang, Language::ZhCn);
        match (self, zh) {
            (Self::Empty, true) => "草稿为空，未发送",
            (Self::Empty, false) => "Draft is empty; nothing was sent",
            (Self::TooLong, true) => "文字超过 4096 个 UTF-16 码元上限",
            (Self::TooLong, false) => "Text exceeds the 4096 UTF-16 code-unit limit",
            (Self::ControlChar, true) => "文字含换行或控制字符，请改用远端回车/退格键",
            (Self::ControlChar, false) => {
                "Text has newline or control characters; use remote Enter/Backspace"
            }
            (Self::Blocked, true) => "输入面板已打开，远端键盘输入已暂停",
            (Self::Blocked, false) => "A panel is open; remote keyboard input is paused",
            (Self::NotHolding, true) => "没有键鼠控制权，文字未发送",
            (Self::NotHolding, false) => "No input control; text was not sent",
            (Self::QueueFull, true) => "发送队列已满，请稍候再试",
            (Self::QueueFull, false) => "Send queue is full; please retry shortly",
            (Self::PasteUnavailable, true) => {
                "中文/非 ASCII 文本需要远端剪贴板权限，未发送后续按键"
            }
            (Self::PasteUnavailable, false) => {
                "Chinese/non-ASCII text needs remote clipboard permission; keys not sent"
            }
            (Self::PasteFailed, true) => "剪贴板提交失败，后续按键已取消",
            (Self::PasteFailed, false) => "Clipboard offer failed; following keys cancelled",
            (Self::PasteTimeout, true) => "剪贴板粘贴超时，后续按键已取消",
            (Self::PasteTimeout, false) => "Clipboard paste timed out; following keys cancelled",
        }
    }
}

/// Validate text before it enters the send path. Control characters (newline,
/// NUL, backspace, tab, ...) are rejected with a reason instead of typed raw or
/// silently dropped. Length is measured in UTF-16 code units.
pub(crate) fn text_error(text: &str) -> Option<KeyInputError> {
    if text.is_empty() {
        return Some(KeyInputError::Empty);
    }
    if text.chars().any(char::is_control) {
        return Some(KeyInputError::ControlChar);
    }
    if text.encode_utf16().count() > MAX_TEXT_UTF16 {
        return Some(KeyInputError::TooLong);
    }
    None
}

/// What the controller does with one message from the Android editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chunk {
    /// Editor dismissed/closed without sending a Coalesce draft.
    Closed,
    /// Direct text committed by the keyboard (or physical IME path).
    Text(String),
    /// Explicit Segment submission with monotonically increasing sequence.
    Segment {
        seq: u64,
        text: String,
    },
    Backspace,
    ForwardDelete,
    Enter,
    KpEnter,
    Escape,
    Physical {
        code: u32,
        down: bool,
        repeat: bool,
    },
    /// Malformed control frame: never typed, never closes the keyboard.
    Ignore,
}

/// Parse one line from `RemoteEditor.poll()`. Explicit prefixes keep payloads
/// unambiguous (`text:` may itself contain colons); legacy bare strings still
/// read as text for compatibility.
pub fn chunk(message: &str) -> Chunk {
    match message {
        "" | "closed" => return Chunk::Closed,
        "\u{8}" | "key:bs" => return Chunk::Backspace,
        "key:fdel" => return Chunk::ForwardDelete,
        "\n" | "key:enter" => return Chunk::Enter,
        "key:kpenter" => return Chunk::KpEnter,
        "key:esc" => return Chunk::Escape,
        _ => {}
    }
    if let Some(text) = message.strip_prefix("text:") {
        return Chunk::Text(text.to_owned());
    }
    if let Some(rest) = message.strip_prefix("send:") {
        return match rest.split_once(':') {
            Some((seq, text)) if !text.is_empty() => match seq.parse::<u64>() {
                Ok(seq) if seq > 0 => Chunk::Segment {
                    seq,
                    text: text.to_owned(),
                },
                _ => Chunk::Ignore,
            },
            _ => Chunk::Ignore,
        };
    }
    if let Some(rest) = message.strip_prefix("pkey:") {
        let parts: Vec<&str> = rest.split(':').collect();
        if parts.len() == 3
            && matches!(parts[1], "0" | "1")
            && matches!(parts[2], "0" | "1")
            && let Ok(code) = parts[0].parse::<u32>()
        {
            return Chunk::Physical {
                code,
                down: parts[1] == "1",
                repeat: parts[2] == "1",
            };
        }
        return Chunk::Ignore;
    }
    Chunk::Text(message.to_owned())
}

/// How long the direct style waits for the next character before it sends the
/// ones it has. Plain printable ASCII never waits (it goes straight to the HID
/// queue); only text needing clipboard paste waits to form one paste.
pub const COALESCE: Duration = Duration::from_millis(60);

/// Text the direct style has taken from the keyboard but not sent yet.
#[derive(Clone, Debug, Default)]
pub struct Coalesce {
    pending: String,
    since: Option<Instant>,
}

impl Coalesce {
    pub fn new() -> Self {
        Self::default()
    }

    /// A string the keyboard committed. Plain printable ASCII (any length up to
    /// the caller's limit) goes at once; anything else joins the paste batch.
    pub fn push(&mut self, text: &str, now: Instant) -> Option<String> {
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

    /// The string to send once the keyboard has been quiet for [`COALESCE`].
    pub fn due(&mut self, now: Instant) -> Option<String> {
        let since = self.since?;
        if now.duration_since(since) < COALESCE {
            return None;
        }
        self.take()
    }

    /// Explicit flush into the send FIFO before a key tap. Never call this for
    /// dismissal/close/focus-loss — use [`Self::clear`] there.
    pub fn take(&mut self) -> Option<String> {
        self.since = None;
        (!self.pending.is_empty()).then(|| std::mem::take(&mut self.pending))
    }

    /// Drop pending draft without returning it: closing/cancelling/switching
    /// pages or losing focus never sends held text to the remote.
    pub fn clear(&mut self) {
        self.pending.clear();
        self.since = None;
    }

    /// How long until `pending` is due, when something is waiting.
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        let since = self.since?;
        Some(COALESCE.saturating_sub(now.saturating_duration_since(since)))
    }

    /// What is waiting, for a caller that must say so.
    #[allow(dead_code)]
    pub fn pending(&self) -> &str {
        &self.pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dismissed_editor_sends_nothing() {
        assert_eq!(chunk(""), Chunk::Closed);
        assert_eq!(chunk("closed"), Chunk::Closed);
    }

    #[test]
    fn the_buttons_are_read_as_keys_in_either_style() {
        assert_eq!(chunk("\u{8}"), Chunk::Backspace);
        assert_eq!(chunk("\n"), Chunk::Enter);
        assert_eq!(chunk("hello"), Chunk::Text("hello".to_owned()));
        assert_eq!(chunk("中文"), Chunk::Text("中文".to_owned()));
        assert_eq!(chunk("key:fdel"), Chunk::ForwardDelete);
        assert_eq!(chunk("key:kpenter"), Chunk::KpEnter);
        assert_eq!(chunk("key:esc"), Chunk::Escape);
        assert_eq!(chunk("text:a:b"), Chunk::Text("a:b".to_owned()));
        assert_eq!(
            chunk("send:7:a:b:中文"),
            Chunk::Segment {
                seq: 7,
                text: "a:b:中文".to_owned()
            }
        );
        assert_eq!(chunk("send:0:x"), Chunk::Ignore);
        assert_eq!(chunk("send:abc:hi"), Chunk::Ignore);
        assert_eq!(
            chunk("pkey:29:1:0"),
            Chunk::Physical {
                code: 29,
                down: true,
                repeat: false
            }
        );
        assert_eq!(chunk("pkey:xx:1:0"), Chunk::Ignore);
        assert_eq!(chunk("pkey:29:2:0"), Chunk::Ignore);
    }

    #[test]
    fn a_plain_string_is_sent_without_waiting() {
        let now = Instant::now();
        let mut coalesce = Coalesce::new();
        assert_eq!(coalesce.push("a", now), Some("a".to_owned()));
        assert_eq!(coalesce.push("hello", now), Some("hello".to_owned()));
        assert_eq!(coalesce.pending(), "");
        assert_eq!(coalesce.due(now), None);
    }

    #[test]
    fn text_that_needs_a_paste_leaves_as_one_string() {
        let now = Instant::now();
        let mut coalesce = Coalesce::new();
        assert_eq!(coalesce.push("中", now), None);
        assert_eq!(coalesce.push("文", now + Duration::from_millis(10)), None);
        assert_eq!(coalesce.remaining(now), Some(COALESCE));
        assert_eq!(coalesce.due(now + Duration::from_millis(30)), None);
        assert_eq!(coalesce.due(now + COALESCE), Some("中文".to_owned()));
        assert_eq!(coalesce.pending(), "");
        assert_eq!(coalesce.due(now + COALESCE * 2), None);
    }

    #[test]
    fn a_mixed_string_waits_as_a_whole() {
        let now = Instant::now();
        let mut coalesce = Coalesce::new();
        assert_eq!(coalesce.push("a", now), Some("a".to_owned()));
        assert_eq!(coalesce.push("中文", now), None);
        assert_eq!(coalesce.due(now + COALESCE), Some("中文".to_owned()));
    }

    /// New contract: closing/cancelling/losing focus clears held text with no
    /// send; explicit `take()` is only for flushing ahead of a key tap.
    #[test]
    fn closing_the_keyboard_clears_coalesce_without_sending() {
        let now = Instant::now();
        let mut coalesce = Coalesce::new();
        assert_eq!(coalesce.push("中文", now), None);
        coalesce.clear();
        assert_eq!(coalesce.pending(), "");
        assert_eq!(coalesce.remaining(now + COALESCE * 10), None);
        assert_eq!(coalesce.take(), None);
        assert_eq!(coalesce.due(now + COALESCE * 10), None);

        assert_eq!(coalesce.push("再", now), None);
        assert_eq!(coalesce.take(), Some("再".to_owned()));
        assert_eq!(coalesce.take(), None);
        assert_eq!(coalesce.pending(), "");
    }

    #[test]
    fn text_limits_count_utf16_units_and_reject_control_chars() {
        assert_eq!(text_error("abc"), None);
        assert_eq!(text_error(""), Some(KeyInputError::Empty));
        assert_eq!(text_error("a\nb"), Some(KeyInputError::ControlChar));
        assert_eq!(text_error("a\u{8}b"), Some(KeyInputError::ControlChar));
        assert_eq!(text_error("a\0b"), Some(KeyInputError::ControlChar));
        assert_eq!(text_error(&"x".repeat(MAX_TEXT_UTF16)), None);
        assert_eq!(
            text_error(&"x".repeat(MAX_TEXT_UTF16 + 1)),
            Some(KeyInputError::TooLong)
        );
        // 2048 emoji = 4096 UTF-16 units (fits); 2049 = 4098 (rejected).
        assert_eq!(text_error(&"😀".repeat(2048)), None);
        assert_eq!(text_error(&"😀".repeat(2049)), Some(KeyInputError::TooLong));
        for lang in [Language::ZhCn, Language::En] {
            assert!(!KeyInputError::ControlChar.text_for(lang).is_empty());
            assert_ne!(
                KeyInputError::PasteTimeout.text_for(Language::ZhCn),
                KeyInputError::PasteTimeout.text_for(Language::En)
            );
        }
    }
}
