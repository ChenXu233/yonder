//! The `INPUT` frames this controller sends, and the key table behind them.
//!
//! The message grammar is the desktop's (`src/protocol/input.rs`): keys are HID
//! usages `(page << 16) | id`, absolute positions are normalized to the screen
//! the picture comes from, wheel deltas are in 1/120 of a notch, and the
//! buttons are 1 (left), 2 (right), 16 (middle), 32 (X1) and 64 (X2). Only the
//! bodies a controller sends are declared here. The key table itself is the
//! bar's (`crate::ui::keys`), because the bar is what names a key.

#[cfg(test)]
use crate::ui::keys::key;
use prost::Message as _;



#[derive(Clone, PartialEq, prost::Message)]
struct InputMessage {
    #[prost(oneof = "Kind", tags = "1,3,5,6,8")]
    kind: Option<Kind>,
}

#[derive(Clone, PartialEq, prost::Oneof)]
enum Kind {
    #[prost(message, tag = "1")]
    Key(Key),
    #[prost(message, tag = "3")]
    MouseAbsolute(MouseAbsolute),
    #[prost(message, tag = "5")]
    MouseButton(MouseButton),
    #[prost(message, tag = "6")]
    MouseWheel(MouseWheel),
    #[prost(message, tag = "8")]
    Heartbeat(Heartbeat),
}

#[derive(Clone, PartialEq, prost::Message)]
struct Key {
    #[prost(uint32, tag = "1")]
    usage: u32,
    #[prost(bool, tag = "2")]
    down: bool,
    #[prost(bool, tag = "3")]
    repeat: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
struct MouseAbsolute {
    /// Written even when it is screen 0: without it the host uses whichever
    /// screen it considers current.
    #[prost(int32, optional, tag = "1")]
    screen_id: Option<i32>,
    #[prost(double, tag = "2")]
    x: f64,
    #[prost(double, tag = "3")]
    y: f64,
}

#[derive(Clone, PartialEq, prost::Message)]
struct MouseButton {
    #[prost(uint32, tag = "1")]
    button: u32,
    #[prost(bool, tag = "2")]
    down: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
struct MouseWheel {
    #[prost(sint32, tag = "1")]
    dx: i32,
    #[prost(sint32, tag = "2")]
    dy: i32,
}

#[derive(Clone, PartialEq, prost::Message)]
struct Heartbeat {}

fn frame(kind: Kind) -> Vec<u8> {
    farwing_protocol::peer::encode(
        farwing_protocol::peer::FrameType::Input,
        0,
        0,
        &InputMessage { kind: Some(kind) }.encode_to_vec(),
    )
}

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

    /// The frame the desktop reader expects: `FW` v2, INPUT, no flags, id 0.
    fn body(bytes: &[u8]) -> &[u8] {
        let (header, body) = farwing_protocol::peer::decode(bytes).unwrap();
        assert_eq!(header.frame_type(), Some(farwing_protocol::peer::FrameType::Input));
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
