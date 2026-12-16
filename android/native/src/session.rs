//! Android presentation of the stream negotiated by the shared controller.
pub use farwing_client_core::features::stream_control::{control_turn::TurnRequest, wire::*};

pub trait Picture {
    fn effective_quality(&self) -> Option<farwing_protocol::session::Quality>;
    fn effective_fps(&self) -> Option<u32>;
}

impl Picture for StreamState {
    /// The tier the picture is actually encoded at.
    fn effective_quality(&self) -> Option<farwing_protocol::session::Quality> {
        self.tracks
            .iter()
            .find(|track| track.track == 0)
            .or_else(|| self.tracks.first())
            .map(|track| track.quality().session())
    }
    /// The frame rate the picture is actually encoded at.
    fn effective_fps(&self) -> Option<u32> {
        self.tracks
            .first()
            .map(|track| track.fps)
            .filter(|fps| *fps > 0)
    }
}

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
    use prost::Message as _;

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
        let held = StreamSettings::from(crate::prefs::default_stream());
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
            settings: Some(StreamSettings::from(crate::prefs::default_stream())),
            limits: Some(StreamLimits {
                codecs: vec![Codec::H264 as i32],
                chroma444: false,
                hdr: false,
                max_quality: Quality::Ultra as i32,
                lossless: false,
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
        let received = decode(&frame).unwrap().expect("decode");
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
            state
                .limits
                .as_ref()
                .map(|limits| limits.max_quality().session()),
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
        let wire = StreamSettings::from(settings);
        assert_eq!(wire.quality, Quality::Lossless as i32);
        assert_eq!(wire.quality, 6);
        assert_eq!(wire.quality().session(), Q::Lossless);
        assert_eq!(
            farwing_protocol::session::StreamSettings::from(wire).quality,
            Q::Lossless
        );
    }

    /// A request is answered with the same non-zero request ID.
    #[test]
    fn a_request_is_addressed_by_its_sequence() {
        assert_eq!(request_id(1), 1);
        assert_eq!(request_id(2), 2);
        let frame = request(
            2,
            SessionBody::StreamRequest(StreamRequest::between(
                StreamSettings::from(crate::prefs::default_stream()),
                StreamSettings::from(crate::prefs::default_stream()),
            )),
        );
        let received = decode(&frame).unwrap().expect("decode");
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
        let received = decode(&frame).unwrap().expect("decode");
        assert_eq!(received.request_id, 0);
        let SessionBody::ReceiverStats(round) = received.body.expect("a body") else {
            panic!("a ReceiverStats push");
        };
        assert_eq!(round.receive_fps, 60.0);
        assert_eq!(round.dropped_frames, 2);
    }
}
