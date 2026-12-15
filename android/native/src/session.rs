//! The `SESSION` frames this controller speaks: the stream it asks for
//! (`StreamRequest`) and the state the host reports back (`StreamState`).
//!
//! The message grammar is the desktop's (`src/features/stream_control/wire.rs`)
//! — same tags, same enums — so a phone and a Windows viewer ask a host for a
//! stream in exactly the same words. Only the bodies a controller uses are
//! declared here; the host answers with the messages below and ignores the
//! rest of the vocabulary.

use prost::Message as _;

/// Stream quality (`farwing_protocol::session::Quality`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum Quality {
    Auto = 0,
    Low = 1,
    Standard = 2,
    High = 3,
    Ultra = 4,
    Custom = 5,
    Lossless = 6,
}

/// Video codecs (0: the host chooses).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, prost::Enumeration)]
#[repr(i32)]
pub enum Codec {
    Unspecified = 0,
    H264 = 1,
    Hevc = 2,
    Av1 = 3,
}

/// What gives way on a weak network (`farwing_protocol::session::WeakNetwork`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, prost::Enumeration)]
#[repr(i32)]
pub enum WeakNetwork {
    Bitrate = 0,
    FrameRate = 1,
}

impl Quality {
    fn of(quality: farwing_protocol::session::Quality) -> Self {
        use farwing_protocol::session::Quality as Q;
        match quality {
            Q::Auto => Self::Auto,
            Q::Low => Self::Low,
            Q::Standard => Self::Standard,
            Q::High => Self::High,
            Q::Ultra => Self::Ultra,
            Q::Custom => Self::Custom,
            Q::Lossless => Self::Lossless,
        }
    }
    fn protocol(self) -> farwing_protocol::session::Quality {
        use farwing_protocol::session::Quality as Q;
        match self {
            Self::Auto => Q::Auto,
            Self::Low => Q::Low,
            Self::Standard => Q::Standard,
            Self::High => Q::High,
            Self::Ultra => Q::Ultra,
            Self::Custom => Q::Custom,
            Self::Lossless => Q::Lossless,
        }
    }
}

impl WeakNetwork {
    fn of(weak: farwing_protocol::session::WeakNetwork) -> Self {
        use farwing_protocol::session::WeakNetwork as W;
        match weak {
            W::Bitrate => Self::Bitrate,
            W::FrameRate => Self::FrameRate,
        }
    }
    fn protocol(self) -> farwing_protocol::session::WeakNetwork {
        use farwing_protocol::session::WeakNetwork as W;
        match self {
            Self::Bitrate => W::Bitrate,
            Self::FrameRate => W::FrameRate,
        }
    }
}

/// The stream as it travels (`farwing_protocol::session::StreamSettings`).
#[derive(Clone, Copy, PartialEq, Eq, prost::Message)]
pub struct StreamSettings {
    #[prost(enumeration = "Quality", tag = "1")]
    pub quality: i32,
    #[prost(uint32, tag = "2")]
    pub bitrate_kbps: u32,
    #[prost(uint32, tag = "3")]
    pub fps: u32,
    #[prost(bool, tag = "4")]
    pub chroma444: bool,
    #[prost(bool, tag = "5")]
    pub hdr: bool,
    #[prost(enumeration = "Codec", tag = "6")]
    pub codec: i32,
    #[prost(bool, tag = "7")]
    pub cursor: bool,
    #[prost(enumeration = "WeakNetwork", tag = "8")]
    pub weak_network: i32,
    #[prost(bool, tag = "9")]
    pub cinema: bool,
}

impl StreamSettings {
    pub fn of(settings: farwing_protocol::session::StreamSettings) -> Self {
        Self {
            quality: Quality::of(settings.quality) as i32,
            bitrate_kbps: settings.bitrate_kbps,
            fps: settings.fps,
            chroma444: settings.chroma444,
            hdr: settings.hdr,
            codec: settings
                .codec
                .map(|codec| match codec {
                    farwing_protocol::session::Codec::H264 => Codec::H264 as i32,
                    farwing_protocol::session::Codec::Hevc => Codec::Hevc as i32,
                    farwing_protocol::session::Codec::Av1 => Codec::Av1 as i32,
                })
                .unwrap_or(Codec::Unspecified as i32),
            cursor: settings.cursor,
            weak_network: WeakNetwork::of(settings.weak_network) as i32,
            cinema: settings.cinema,
        }
    }
    /// The tier this settings value names, in the type the settings page and
    /// the offer speak.
    pub fn quality_of(&self) -> farwing_protocol::session::Quality {
        Quality::try_from(self.quality)
            .unwrap_or(Quality::Auto)
            .protocol()
    }
    /// What gives way on a weak link, in the type the settings page speaks.
    pub fn weak_network_of(&self) -> farwing_protocol::session::WeakNetwork {
        WeakNetwork::try_from(self.weak_network)
            .unwrap_or(WeakNetwork::FrameRate)
            .protocol()
    }
    /// The value off the wire, as the protocol type the app keeps.
    pub fn into_protocol(self) -> farwing_protocol::session::StreamSettings {
        use farwing_protocol::session::{Codec as C, StreamSettings};
        StreamSettings {
            quality: self.quality_of(),
            bitrate_kbps: self.bitrate_kbps,
            fps: self.fps,
            chroma444: self.chroma444,
            hdr: self.hdr,
            codec: match Codec::try_from(self.codec) {
                Ok(Codec::H264) => Some(C::H264),
                Ok(Codec::Hevc) => Some(C::Hevc),
                Ok(Codec::Av1) => Some(C::Av1),
                _ => None,
            },
            cursor: self.cursor,
            weak_network: self.weak_network_of(),
            cinema: self.cinema,
        }
    }
}

/// A change of some of [`StreamSettings`]; absent fields stay as the host
/// holds them.
#[derive(Clone, Copy, PartialEq, Eq, prost::Message)]
pub struct StreamRequest {
    #[prost(enumeration = "Quality", optional, tag = "1")]
    pub quality: Option<i32>,
    #[prost(uint32, optional, tag = "2")]
    pub bitrate_kbps: Option<u32>,
    #[prost(uint32, optional, tag = "3")]
    pub fps: Option<u32>,
    #[prost(bool, optional, tag = "4")]
    pub chroma444: Option<bool>,
    #[prost(bool, optional, tag = "5")]
    pub hdr: Option<bool>,
    #[prost(enumeration = "Codec", optional, tag = "6")]
    pub codec: Option<i32>,
    #[prost(bool, optional, tag = "7")]
    pub cursor: Option<bool>,
    #[prost(enumeration = "WeakNetwork", optional, tag = "8")]
    pub weak_network: Option<i32>,
    #[prost(bool, optional, tag = "9")]
    pub cinema: Option<bool>,
}

impl StreamRequest {
    /// What changed between the settings the host holds and the ones wanted.
    /// An unchanged setting is left out, so the host applies one field.
    pub fn between(held: StreamSettings, wanted: StreamSettings) -> Self {
        Self {
            quality: (held.quality != wanted.quality).then_some(wanted.quality),
            bitrate_kbps: (held.bitrate_kbps != wanted.bitrate_kbps).then_some(wanted.bitrate_kbps),
            fps: (held.fps != wanted.fps).then_some(wanted.fps),
            chroma444: (held.chroma444 != wanted.chroma444).then_some(wanted.chroma444),
            hdr: (held.hdr != wanted.hdr).then_some(wanted.hdr),
            codec: (held.codec != wanted.codec).then_some(wanted.codec),
            cursor: (held.cursor != wanted.cursor).then_some(wanted.cursor),
            weak_network: (held.weak_network != wanted.weak_network).then_some(wanted.weak_network),
            cinema: (held.cinema != wanted.cinema).then_some(wanted.cinema),
        }
    }
    pub fn is_empty(&self) -> bool {
        *self
            == Self {
                quality: None,
                bitrate_kbps: None,
                fps: None,
                chroma444: None,
                hdr: None,
                codec: None,
                cursor: None,
                weak_network: None,
                cinema: None,
            }
    }
}

/// What this host can send this controller.
#[derive(Clone, PartialEq, prost::Message)]
pub struct StreamLimits {
    #[prost(enumeration = "Codec", repeated, tag = "1")]
    pub codecs: Vec<i32>,
    #[prost(bool, tag = "2")]
    pub chroma444: bool,
    #[prost(bool, tag = "3")]
    pub hdr: bool,
    /// The highest tier a decoder and an encoder share.
    #[prost(enumeration = "Quality", tag = "4")]
    pub max_quality: i32,
}

impl StreamLimits {
    /// The best tier this host offers.
    pub fn best_quality(&self) -> farwing_protocol::session::Quality {
        Quality::try_from(self.max_quality)
            .unwrap_or(Quality::Ultra)
            .protocol()
    }
}

/// One video track as the host sends it.
#[derive(Clone, PartialEq, prost::Message)]
pub struct TrackState {
    #[prost(uint32, tag = "1")]
    pub track: u32,
    #[prost(int32, tag = "2")]
    pub screen: i32,
    #[prost(enumeration = "Codec", tag = "3")]
    pub codec: i32,
    #[prost(bool, tag = "4")]
    pub chroma444: bool,
    #[prost(bool, tag = "5")]
    pub hdr: bool,
    #[prost(bool, tag = "6")]
    pub bit10: bool,
    /// The tier in effect (automatic resolved).
    #[prost(enumeration = "Quality", tag = "7")]
    pub quality: i32,
    #[prost(uint32, tag = "10")]
    pub fps: u32,
    #[prost(bool, tag = "11")]
    pub hardware: bool,
    #[prost(string, tag = "12")]
    pub encoder: String,
    #[prost(string, tag = "13")]
    pub capture: String,
}

impl TrackState {
    /// The tier this track is encoded at.
    pub fn quality_of(&self) -> farwing_protocol::session::Quality {
        Quality::try_from(self.quality)
            .unwrap_or(Quality::Standard)
            .protocol()
    }
}

/// The stream as the host holds and sends it to this controller.
#[derive(Clone, PartialEq, prost::Message)]
pub struct StreamState {
    /// Grows with every change; older states are dropped.
    #[prost(uint64, tag = "1")]
    pub revision: u64,
    /// What this controller asked for, as the host holds it.
    #[prost(message, optional, tag = "2")]
    pub settings: Option<StreamSettings>,
    #[prost(message, optional, tag = "3")]
    pub limits: Option<StreamLimits>,
    #[prost(message, repeated, tag = "4")]
    pub tracks: Vec<TrackState>,
}

impl StreamState {
    /// The tier the picture is actually encoded at.
    pub fn effective_quality(&self) -> Option<farwing_protocol::session::Quality> {
        self.tracks
            .iter()
            .find(|track| track.track == 0)
            .or_else(|| self.tracks.first())
            .map(TrackState::quality_of)
    }
    /// The frame rate the picture is actually encoded at.
    pub fn effective_fps(&self) -> Option<u32> {
        self.tracks
            .first()
            .map(|track| track.fps)
            .filter(|fps| *fps > 0)
    }
}

/// What this controller's receive path is doing, once a second, to the host.
/// The host caps the frame rate of every stream while this controller's
/// decoder falls behind.
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct ReceiverStats {
    #[prost(float, tag = "1")]
    pub receive_fps: f32,
    #[prost(float, tag = "2")]
    pub decode_fps: f32,
    #[prost(float, tag = "3")]
    pub render_fps: f32,
    #[prost(float, tag = "4")]
    pub decode_delay_ms: f32,
    #[prost(uint32, tag = "5")]
    pub dropped_frames: u32,
}

/// Take (`true`) or release (`false`) the control token
/// (`src/features/stream_control/control_turn.rs`).
#[derive(Clone, Copy, PartialEq, prost::Message)]
pub struct TurnRequest {
    #[prost(bool, tag = "1")]
    pub take: bool,
    /// Restoring the previous control state rather than answering a user
    /// action: the host grants it only to the holder or to a participant
    /// alone in the session.
    #[prost(bool, tag = "2")]
    pub automatic: bool,
    /// Without the `control` grant, ask the host's user for control in this
    /// session only.
    #[prost(bool, tag = "3")]
    pub ask: bool,
}

/// A `SESSION` body, by the tags the desktop's `SessionMessage` uses.
#[derive(Clone, PartialEq, prost::Message)]
pub struct SessionMessage {
    #[prost(oneof = "SessionBody", tags = "2,7,10,17")]
    pub body: Option<SessionBody>,
}

#[derive(Clone, PartialEq, prost::Oneof)]
pub enum SessionBody {
    /// The stream the host holds and sends this controller (`StreamState`).
    #[prost(message, tag = "2")]
    Stream(StreamState),
    #[prost(message, tag = "7")]
    ReceiverStats(ReceiverStats),
    #[prost(message, tag = "10")]
    StreamRequest(StreamRequest),
    /// Take or release the control token; an empty answer, or `PeerError`
    /// naming why not.
    #[prost(message, tag = "17")]
    ControlTurn(TurnRequest),
}

/// One `SESSION` push of `body` (request ID 0, never answered).
pub fn push(body: SessionBody) -> Vec<u8> {
    frame(0, 0, body)
}

/// One `SESSION` request of `sequence`, answered with the same request ID.
pub fn request(sequence: i64, body: SessionBody) -> Vec<u8> {
    frame(request_id(sequence), 0, body)
}

fn frame(request_id: u32, flags: u8, body: SessionBody) -> Vec<u8> {
    let message = SessionMessage { body: Some(body) };
    farwing_protocol::peer::encode(
        farwing_protocol::peer::FrameType::Session,
        flags,
        request_id,
        &message.encode_to_vec(),
    )
}

/// The FPP request ID of a controller request sequence: sequences start at 1
/// and only grow; 0 is reserved for pushes.
pub fn request_id(sequence: i64) -> u32 {
    ((sequence - 1).rem_euclid(i64::from(u32::MAX)) + 1) as u32
}

/// A `SESSION` frame as this controller reads it.
pub struct Received {
    pub request_id: u32,
    /// Set on a failed reply to one of this controller's requests; the body
    /// is then absent.
    pub error: Option<farwing_protocol::peer::PeerError>,
    pub body: Option<SessionBody>,
}

/// Decode `bytes` if it is a `SESSION` frame; `None` for any other frame.
pub fn decode(bytes: &[u8]) -> Option<Received> {
    let (header, body) = farwing_protocol::peer::decode(bytes).ok()?;
    if header.frame_type() != Some(farwing_protocol::peer::FrameType::Session) {
        return None;
    }
    if header.is_error() {
        let error = farwing_protocol::peer::PeerError::decode(body).ok()?;
        return Some(Received {
            request_id: header.request_id,
            error: Some(error),
            body: None,
        });
    }
    let message = SessionMessage::decode(body).ok()?;
    Some(Received {
        request_id: header.request_id,
        error: None,
        body: message.body,
    })
}

/// Why a stream change was refused, in the interface language.
pub fn refusal_text(error: &farwing_protocol::peer::PeerError) -> String {
    use farwing_protocol::peer::error_code;
    match error.code.as_str() {
        error_code::UNSUPPORTED => "被控端不支持这项设置。".to_owned(),
        error_code::BAD_REQUEST => {
            if error.reason == "invalid" {
                "这项画质设置超出被控端的能力。".to_owned()
            } else if error.reason == "updating" {
                "被控端正在更新设置，稍后再试。".to_owned()
            } else {
                "被控端未接受这项画质设置。".to_owned()
            }
        }
        _ => "被控端未接受这项画质设置。".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tags are the desktop's: a phone's `StreamRequest` has to decode as
    /// `StreamRequest` on the host, which reads fields `quality` (1),
    /// `bitrate_kbps` (2), `fps` (3), `codec` (6), `cursor` (7),
    /// `weak_network` (8), `cinema` (9).
    #[test]
    fn a_stream_request_uses_the_hosts_field_numbers() {
        let request = StreamRequest {
            quality: Some(Quality::High as i32),
            bitrate_kbps: None,
            fps: Some(30),
            chroma444: None,
            hdr: None,
            codec: None,
            cursor: None,
            weak_network: Some(WeakNetwork::FrameRate as i32),
            cinema: None,
        };
        let mut encoded = Vec::new();
        request.encode(&mut encoded).expect("encode");

        // field 1 (quality), varint 3; field 3 (fps), varint 30; field 8
        // (weak_network), varint 1.
        assert_eq!(encoded, vec![0x08, 3, 0x18, 30, 0x40, 1]);
    }

    /// Only what changed is sent: the host keeps every field the request
    /// leaves out.
    #[test]
    fn a_request_carries_only_what_changed() {
        let held = StreamSettings::of(crate::prefs::default_stream());
        let mut wanted = held;
        wanted.quality = Quality::Low as i32;

        let request = StreamRequest::between(held, wanted);
        assert_eq!(request.quality, Some(Quality::Low as i32));
        assert_eq!(request.fps, None);
        assert_eq!(request.cursor, None);
        assert!(!request.is_empty());

        assert!(StreamRequest::between(held, held).is_empty());
    }

    /// A `StreamState` push tells the phone what the picture became, which is
    /// what the settings page shows for an automatic tier.
    #[test]
    fn the_hosts_stream_state_reports_the_tier_in_effect() {
        let state = StreamState {
            revision: 7,
            settings: Some(StreamSettings::of(crate::prefs::default_stream())),
            limits: Some(StreamLimits {
                codecs: vec![Codec::H264 as i32],
                chroma444: false,
                hdr: false,
                max_quality: Quality::Ultra as i32,
            }),
            tracks: vec![TrackState {
                track: 0,
                screen: 0,
                codec: Codec::H264 as i32,
                chroma444: false,
                hdr: false,
                bit10: false,
                quality: Quality::High as i32,
                fps: 60,
                hardware: true,
                encoder: "nvenc".to_owned(),
                capture: "dxgi".to_owned(),
            }],
        };
        let frame = push(SessionBody::Stream(state));
        let received = decode(&frame).expect("decode");
        assert_eq!(received.request_id, 0);
        assert!(received.error.is_none());
        let Some(SessionBody::Stream(state)) = received.body else {
            panic!("a StreamState push");
        };
        assert_eq!(state.revision, 7);
        assert_eq!(
            state.effective_quality(),
            Some(farwing_protocol::session::Quality::High)
        );
        assert_eq!(state.effective_fps(), Some(60));
        assert_eq!(
            state.limits.as_ref().map(StreamLimits::best_quality),
            Some(farwing_protocol::session::Quality::Ultra)
        );
    }

    /// A newer host can report Lossless; the wire enum keeps its value so the
    /// message still decodes, and the UI decides how to present it.
    #[test]
    fn the_lossless_tier_travels_through_the_proto_enum() {
        use farwing_protocol::session::Quality as Q;
        let mut settings = crate::prefs::default_stream();
        settings.quality = Q::Lossless;
        let wire = StreamSettings::of(settings);
        assert_eq!(wire.quality, Quality::Lossless as i32);
        assert_eq!(wire.quality, 6);
        assert_eq!(wire.quality_of(), Q::Lossless);
        assert_eq!(wire.into_protocol().quality, Q::Lossless);
    }

    /// A request is answered with the same non-zero request ID.
    #[test]
    fn a_request_is_addressed_by_its_sequence() {
        assert_eq!(request_id(1), 1);
        assert_eq!(request_id(2), 2);
        let frame = request(
            2,
            SessionBody::StreamRequest(StreamRequest::between(
                StreamSettings::of(crate::prefs::default_stream()),
                StreamSettings::of(crate::prefs::default_stream()),
            )),
        );
        let received = decode(&frame).expect("decode");
        assert_eq!(received.request_id, 2);
        assert!(received.error.is_none());
    }

    /// The receive report is still the bytes the host reads, now that prost
    /// encodes them instead of a hand-rolled writer.
    #[test]
    fn receiver_stats_encode_as_the_session_message_the_host_reads() {
        let stats = ReceiverStats {
            receive_fps: 60.0,
            decode_fps: 60.0,
            render_fps: 60.0,
            decode_delay_ms: 4.0,
            dropped_frames: 2,
        };
        let frame = push(SessionBody::ReceiverStats(stats));
        let received = decode(&frame).expect("decode");
        assert_eq!(received.request_id, 0);
        let SessionBody::ReceiverStats(round) = received.body.expect("a body") else {
            panic!("a ReceiverStats push");
        };
        assert_eq!(round.receive_fps, 60.0);
        assert_eq!(round.dropped_frames, 2);
    }
}
