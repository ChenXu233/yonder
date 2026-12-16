//! Android gesture and key adapters for the shared HID input protocol.
use farwing_client_core::protocol::input::{
    Heartbeat, InputKind as Kind, Key, MouseAbsolute, MouseButton, MouseWheel, encode as frame,
};

/// A pointer position on `screen`, normalized to that screen.
pub fn absolute(screen: Option<i32>, x: f64, y: f64) -> Vec<u8> {
    frame(Kind::MouseAbsolute(MouseAbsolute {
        screen_id: screen,
        x: x.clamp(0.0, 1.0),
        y: y.clamp(0.0, 1.0),
    }))
}

pub fn button(button: u32, down: bool) -> Vec<u8> {
    frame(Kind::MouseButton(MouseButton { button, down }))
}

/// `dx`/`dy` in 1/120 of a notch; a positive `dy` turns the wheel away from
/// the user, so the page goes up.
pub fn wheel(dx: i32, dy: i32) -> Vec<u8> {
    frame(Kind::MouseWheel(MouseWheel { dx, dy }))
}

pub fn key_press(usage: u32, down: bool, repeat: bool) -> Vec<u8> {
    frame(Kind::Key(Key {
        usage,
        down,
        repeat,
    }))
}

/// Keep-alive while keys or buttons are held. Any `INPUT` frame also counts.
pub fn heartbeat() -> Vec<u8> {
    frame(Kind::Heartbeat(Heartbeat {}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::keys::key;
    use farwing_client_core::protocol::input::InputMessage;
    use prost::Message as _;

    /// The frame the desktop reader expects: `FW` v2, INPUT, no flags, id 0.
    fn body(bytes: &[u8]) -> &[u8] {
        let (header, body) = farwing_protocol::peer::decode(bytes).unwrap();
        assert_eq!(
            header.frame_type(),
            Some(farwing_protocol::peer::FrameType::Input)
        );
        assert!(!header.is_response());
        assert_eq!(header.request_id, 0);
        body
    }

    /// The desktop's byte examples (`docs/protocol/web-control-brief.md` §2.9)
    /// are the contract: a phone speaks the same words as a browser.
    #[test]
    fn the_pointer_and_buttons_encode_as_the_desktop_reads_them() {
        // Left button down: field 5, `button` 1, `down` true.
        assert_eq!(body(&button(1, true)), [0x2a, 0x04, 0x08, 0x01, 0x10, 0x01]);
        assert_eq!(body(&button(1, false)), [0x2a, 0x02, 0x08, 0x01]);
        // Screen 0 is written out: without it the host picks its own screen.
        assert_eq!(
            body(&absolute(Some(0), 0.5, 0.25)),
            [
                0x1a, 0x14, 0x08, 0x00, 0x11, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xe0, 0x3f, 0x19,
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xd0, 0x3f
            ]
        );
        // Wheel one notch towards the user: `dy` −120, zigzag 239.
        assert_eq!(body(&wheel(0, -120)), [0x32, 0x03, 0x10, 0xef, 0x01]);
        // A key: usage 0x070004 (`84 80 1c`), down.
        assert_eq!(
            body(&key_press(key(0x04), true, false)),
            [0x0a, 0x06, 0x08, 0x84, 0x80, 0x1c, 0x10, 0x01]
        );
        assert_eq!(body(&heartbeat()), [0x42, 0x00]);
    }

    /// The pointer never leaves the screen it is aimed at.
    #[test]
    fn the_pointer_is_clamped_to_the_screen() {
        let frame = absolute(Some(1), 1.5, -0.5);
        let (_, body) = farwing_protocol::peer::decode(&frame).unwrap();
        let message = InputMessage::decode(body).unwrap();
        let Some(Kind::MouseAbsolute(position)) = message.kind else {
            panic!("a pointer");
        };
        assert_eq!((position.x, position.y), (1.0, 0.0));
        assert_eq!(position.screen_id, Some(1));
    }
}
