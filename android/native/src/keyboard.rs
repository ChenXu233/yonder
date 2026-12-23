//! Android key codes and US-layout typing on the existing HID input channel.
use crate::ui::keys::{key, usage};

/// Android KeyEvent.KEYCODE_* (not device-specific evdev scan codes).
/// BACK, HOME, power, volume and other system keys stay local.
pub fn physical(code: u32) -> Option<u32> {
    Some(key(match code {
        29..=54 => 0x04 + code - 29, // A-Z
        8..=16 => 0x1e + code - 8,   // 1-9
        7 => 0x27,
        66 | 23 => 0x28, // Enter / D-pad center
        111 => 0x29,
        67 => 0x2a,
        61 => 0x2b,
        62 => 0x2c,
        69..=73 => 0x2d + code - 69, // - = [ ] \
        74 => 0x33,
        75 => 0x34,
        68 => 0x35,
        55 => 0x36,
        56 => 0x37,
        76 => 0x38,
        115 => 0x39,
        131..=142 => 0x3a + code - 131, // F1-F12
        120 => 0x46,
        116 => 0x47,
        121 => 0x48,
        124 => 0x49,
        122 => 0x4a,
        92 => 0x4b,
        112 => 0x4c,
        123 => 0x4d,
        93 => 0x4e,
        22 => 0x4f,
        21 => 0x50,
        20 => 0x51,
        19 => 0x52,
        143 => 0x53, // Num Lock
        154..=157 => 0x54 + code - 154,
        160 => 0x58,
        145..=153 => 0x59 + code - 145,
        144 => 0x62,
        158 => 0x63,
        82 => 0x65,
        161 => 0x67,
        113 => 0xe0, // Ctrl, Shift, Alt, Meta: preserve both sides
        59 => 0xe1,
        57 => 0xe2,
        117 => 0xe3,
        114 => 0xe4,
        60 => 0xe5,
        58 => 0xe6,
        118 => 0xe7,
        _ => return None,
    }))
}

/// Whether `text` is non-empty printable US-ASCII (`0x20..=0x7e`), which can
/// always be typed as HID key strokes without clipboard permission regardless
/// of length (up to the caller's 4096 UTF-16 cap).
pub fn is_plain_ascii(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| (32..=126).contains(&b))
}

/// Resolve a whole printable-ASCII submission into US-layout `(usage, shift)`
/// strokes. No 32-character cut-off: long ASCII passwords are typed as keys
/// instead of forced through clipboard paste. Non-ASCII or control characters
/// return `None` so the caller never types half and pastes half.
pub fn strokes(text: &str) -> Option<Vec<(u32, bool)>> {
    if !is_plain_ascii(text) {
        return None;
    }
    text.bytes()
        .map(|c| {
            Some(match c {
                b'a'..=b'z' | b'A'..=b'Z' => (
                    key(4 + u32::from(c.to_ascii_lowercase() - b'a')),
                    c.is_ascii_uppercase(),
                ),
                b' ' => (usage::SPACE, false),
                _ => {
                    let plain = b"1234567890-=[]\\;'`,./";
                    let shifted = b"!@#$%^&*()_+{}|:\"~<>?";
                    let pos = plain
                        .iter()
                        .zip(shifted)
                        .position(|(&a, &b)| c == a || c == b)?;
                    let id = match pos {
                        0..=9 => 0x1e + pos,
                        10..=14 => 0x2d + pos - 10,
                        _ => 0x33 + pos - 15,
                    };
                    (key(id as u32), c == shifted[pos])
                }
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hardware_keys_are_not_android_system_navigation() {
        for code in [3, 4, 24, 25, 26, 187] {
            assert_eq!(physical(code), None);
        }
        assert_eq!(physical(29), Some(key(4)));
        assert_eq!(physical(54), Some(key(29)));
        assert_eq!(physical(113), Some(usage::CTRL_LEFT));
        assert_eq!(physical(60), Some(key(0xe5)));
        assert_eq!(physical(111), Some(usage::ESCAPE));
        assert_eq!(physical(142), Some(key(0x45)));
        assert_eq!(physical(160), Some(key(0x58)));
        assert_eq!(physical(112), Some(usage::DELETE));
    }
    #[test]
    fn ime_uses_us_layout_or_one_whole_paste() {
        for c in 32u8..=126 {
            assert!(strokes(&(c as char).to_string()).is_some());
        }
        assert_eq!(
            strokes("Aa:?!").unwrap(),
            [
                (key(4), true),
                (key(4), false),
                (key(0x33), true),
                (key(0x38), true),
                (key(0x1e), true)
            ]
        );
        assert!(strokes("abc中文").is_none());
        assert!(strokes("\n").is_none());
        assert!(strokes("\u{8}").is_none());
        assert!(strokes("").is_none());
    }
    #[test]
    fn long_ascii_password_maps_to_hid_strokes_not_paste() {
        let password = "A9x!".repeat(16); // 64 printable ASCII chars
        assert_eq!(password.len(), 64);
        let mapped = strokes(&password).expect("64 ASCII maps to HID");
        assert_eq!(mapped.len(), 64);
        assert_eq!(mapped[0], (key(4), true));
        assert_eq!(mapped[1], (key(0x26), false)); // '9' is usage 0x26
        assert!(is_plain_ascii(&password));
        assert!(!is_plain_ascii("密码"));
        assert!(is_plain_ascii("has space")); // space 0x20 is printable ASCII
        assert!(!is_plain_ascii("a\u{7f}b")); // DEL is a control char
        assert!(!is_plain_ascii("\t"));
    }
}
