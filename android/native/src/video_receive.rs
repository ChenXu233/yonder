//! Android's H.264 receive path: bounded packet reordering, access-unit assembly and RTCP feedback.
use crate::net::{DecodeCommand, ReceiverCounters};
use farwing_rtc_wire::h264::{self, Payload};
use std::collections::HashMap;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::rtcp::{
    packet::Packet as RtcpPacket,
    payload_feedbacks::picture_loss_indication::PictureLossIndication,
    transport_feedbacks::transport_layer_nack::{
        TransportLayerNack, nack_pairs_from_sequence_numbers,
    },
};
use webrtc::rtp::packet::Packet as RtpPacket;
use webrtc::rtp_transceiver::rtp_receiver::RTCRtpReceiver;
use webrtc::track::track_remote::TrackRemote;

const REORDER_WINDOW: u16 = 256;
const REPAIR_WAIT: Duration = Duration::from_millis(150);
const NACK_INTERVAL: Duration = Duration::from_millis(50);
const KEYFRAME_INTERVAL: Duration = Duration::from_millis(750);
const FEEDBACK_TICK: Duration = Duration::from_millis(20);
const START_CODE: [u8; 4] = [0, 0, 0, 1];
pub(crate) const MAX_ACCESS_UNIT_BYTES: usize = 8 << 20;

pub(crate) async fn run(
    track: Arc<TrackRemote>,
    receiver: Arc<RTCRtpReceiver>,
    pc: Arc<RTCPeerConnection>,
    decoder: mpsc::SyncSender<DecodeCommand>,
    counters: Arc<ReceiverCounters>,
) {
    let params = receiver.get_parameters().await;
    let Some(primary) = params.codecs.iter().find(|codec| {
        codec
            .capability
            .mime_type
            .eq_ignore_ascii_case("video/H264")
    }) else {
        log::warn!("no H.264 was negotiated on the Android video track");
        return;
    };
    let primary_pt = primary.payload_type;
    let ssrc = track.ssrc();
    let rtx_pt = params.codecs.iter().find_map(|codec| {
        (codec.capability.mime_type.eq_ignore_ascii_case("video/rtx")
            && codec.capability.sdp_fmtp_line.split(';').any(|field| {
                field
                    .trim()
                    .strip_prefix("apt=")
                    .and_then(|value| value.parse::<u8>().ok())
                    == Some(primary_pt)
            }))
        .then_some(codec.payload_type)
    });
    let rtx = match (rtx_pt, track.associated_ssrcs().await) {
        (Some(pt), Ok((_, rtx_ssrc, _))) if rtx_ssrc != 0 => Some((pt, rtx_ssrc)),
        _ => None,
    };

    // TrackRemote reads are not cancel-safe, so each stream is read in its own
    // task. Selecting directly on a track read and a timer can drop packets.
    let (send, mut packets) = tokio::sync::mpsc::channel(usize::from(REORDER_WINDOW));
    let primary_track = Arc::clone(&track);
    let primary_sender = send.clone();
    let mut primary = TrackReader(tokio::spawn(async move {
        while let Ok((packet, _)) = primary_track.read_rtp().await {
            if packet.header.payload_type == primary_pt
                && primary_sender.send(packet).await.is_err()
            {
                break;
            }
        }
    }));
    let _rtx = rtx.map(|(rtx_pt, rtx_ssrc)| {
        let send = send.clone();
        TrackReader(tokio::spawn(async move {
            while let Ok((packet, _)) = track.read_rtx().await {
                if packet.header.payload_type == rtx_pt
                    && packet.header.ssrc == rtx_ssrc
                    && let Some(packet) =
                        farwing_rtc_wire::recover_rtx_packet(packet, primary_pt, ssrc)
                    && send.send(packet).await.is_err()
                {
                    break;
                }
            }
        }))
    });
    drop(send);
    let mut tick = tokio::time::interval(FEEDBACK_TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut state = VideoReceiver::new();
    let mut pending_parameters = Vec::new();
    let mut decoder_needs_idr = false;
    loop {
        let (units, feedback) = tokio::select! {
            _ = &mut primary.0 => return,
            packet = packets.recv() => {
                let Some(packet) = packet else { return };
                (state.receive(packet, Instant::now()), None)
            }
            _ = tick.tick() => state.maintain(Instant::now()),
        };
        for _ in 0..state.assembler.take_dropped() {
            counters.dropped();
        }
        for unit in units {
            if let Unit::Parameters(mut data) = unit {
                if pending_parameters.len() + data.len() > MAX_ACCESS_UNIT_BYTES {
                    pending_parameters.clear();
                }
                pending_parameters.append(&mut data);
                continue;
            }
            let Unit::Picture { data, keyframe } = unit else {
                unreachable!()
            };
            counters.received();
            match flush_parameters(&decoder, &mut pending_parameters) {
                Ok(true) if !decoder_needs_idr || keyframe => {}
                Ok(_) => {
                    counters.dropped();
                    decoder_needs_idr = true;
                    continue;
                }
                Err(()) => return,
            }
            let command = DecodeCommand::AccessUnit {
                data,
                keyframe,
                arrived: Instant::now(),
            };
            match decoder.try_send(command) {
                Ok(()) => decoder_needs_idr = false,
                Err(mpsc::TrySendError::Full(_)) => {
                    decoder_needs_idr = true;
                    counters.dropped();
                }
                Err(mpsc::TrySendError::Disconnected(_)) => return,
            }
        }
        if flush_parameters(&decoder, &mut pending_parameters).is_err() {
            return;
        }
        if let Some(feedback) = feedback.or_else(|| {
            (decoder_needs_idr && state.keyframe_due(Instant::now())).then_some(Feedback::Keyframe)
        }) {
            let packet: Box<dyn RtcpPacket + Send + Sync> = match feedback {
                Feedback::Keyframe => Box::new(PictureLossIndication {
                    sender_ssrc: 1,
                    media_ssrc: ssrc,
                }),
                Feedback::Nack(sequences) => Box::new(TransportLayerNack {
                    sender_ssrc: 1,
                    media_ssrc: ssrc,
                    nacks: nack_pairs_from_sequence_numbers(&sequences),
                }),
            };
            if let Err(error) = pc.write_rtcp(&[packet]).await {
                log::debug!("video feedback stopped: {error}");
                return;
            }
        }
    }
}

// A parameter buffer must enter the FIFO ahead of a picture that uses it.
fn flush_parameters(
    decoder: &mpsc::SyncSender<DecodeCommand>,
    pending: &mut Vec<u8>,
) -> Result<bool, ()> {
    if pending.is_empty() {
        return Ok(true);
    }
    match decoder.try_send(DecodeCommand::Seed(std::mem::take(pending))) {
        Ok(()) => Ok(true),
        Err(mpsc::TrySendError::Full(DecodeCommand::Seed(data))) => {
            *pending = data;
            Ok(false)
        }
        Err(mpsc::TrySendError::Disconnected(_)) => Err(()),
        Err(mpsc::TrySendError::Full(_)) => unreachable!("sent a seed"),
    }
}

struct TrackReader(tokio::task::JoinHandle<()>);

impl Drop for TrackReader {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Feedback {
    Nack(Vec<u16>),
    Keyframe,
}

struct VideoReceiver {
    next: Option<u16>,
    pending: HashMap<u16, RtpPacket>,
    gap_started: Option<Instant>,
    last_nack: Option<Instant>,
    last_keyframe_request: Option<Instant>,
    assembler: AccessUnits,
}

impl VideoReceiver {
    fn new() -> Self {
        Self {
            next: None,
            pending: HashMap::new(),
            gap_started: None,
            last_nack: None,
            last_keyframe_request: None,
            assembler: AccessUnits {
                waiting_for_idr: true,
                ..Default::default()
            },
        }
    }

    fn receive(&mut self, packet: RtpPacket, now: Instant) -> Vec<Unit> {
        let sequence = packet.header.sequence_number;
        let want = *self.next.get_or_insert(sequence);
        let ahead = sequence.wrapping_sub(want);
        if ahead >= 0x8000 {
            return Vec::new(); // stale packet or duplicate of one already processed
        }
        if ahead >= REORDER_WINDOW {
            self.pending.clear();
            self.skip_to(sequence);
        } else if ahead != 0 {
            self.pending.entry(sequence).or_insert(packet);
            self.gap_started.get_or_insert(now);
            return Vec::new();
        }
        self.drain(packet, now)
    }

    fn drain(&mut self, mut packet: RtpPacket, now: Instant) -> Vec<Unit> {
        let mut units = Vec::new();
        loop {
            let next = packet.header.sequence_number.wrapping_add(1);
            self.next = Some(next);
            units.extend(self.assembler.push(&packet));
            let Some(next_packet) = self.pending.remove(&next) else {
                break;
            };
            packet = next_packet;
        }
        if self.pending.is_empty() {
            self.gap_started = None;
            self.last_nack = None;
        } else {
            self.gap_started.get_or_insert(now);
        }
        units
    }

    fn skip_to(&mut self, sequence: u16) {
        self.next = Some(sequence);
        self.gap_started = None;
        self.last_nack = None;
        self.assembler.discontinuity();
    }

    fn maintain(&mut self, now: Instant) -> (Vec<Unit>, Option<Feedback>) {
        let mut units = Vec::new();
        if let (Some(started), Some(want)) = (self.gap_started, self.next) {
            if now.duration_since(started) >= REPAIR_WAIT {
                let nearest = self
                    .pending
                    .keys()
                    .copied()
                    .min_by_key(|seq| seq.wrapping_sub(want));
                if let Some(packet) = nearest.and_then(|seq| self.pending.remove(&seq)) {
                    self.skip_to(packet.header.sequence_number);
                    units = self.drain(packet, now);
                }
            } else if due(self.last_nack, now, NACK_INTERVAL) {
                let furthest = self
                    .pending
                    .keys()
                    .map(|seq| seq.wrapping_sub(want))
                    .max()
                    .unwrap_or(0);
                let missing: Vec<u16> = (0..furthest)
                    .map(|offset| want.wrapping_add(offset))
                    .filter(|seq| !self.pending.contains_key(seq))
                    .take(64)
                    .collect();
                if !missing.is_empty() {
                    self.last_nack = Some(now);
                    return (units, Some(Feedback::Nack(missing)));
                }
            }
        }
        let feedback = (self.assembler.waiting_for_idr && self.keyframe_due(now))
            .then_some(Feedback::Keyframe);
        (units, feedback)
    }

    fn keyframe_due(&mut self, now: Instant) -> bool {
        if self.gap_started.is_none() && due(self.last_keyframe_request, now, KEYFRAME_INTERVAL) {
            self.last_keyframe_request = Some(now);
            true
        } else {
            false
        }
    }
}

fn due(last: Option<Instant>, now: Instant, interval: Duration) -> bool {
    last.is_none_or(|at| now.duration_since(at) >= interval)
}

#[derive(Debug, PartialEq, Eq)]
enum Unit {
    Parameters(Vec<u8>),
    Picture { data: Vec<u8>, keyframe: bool },
}

#[derive(Default)]
struct AccessUnits {
    timestamp: Option<u32>,
    data: Vec<u8>,
    fragment: Option<u8>,
    damaged: bool,
    discard_next: bool,
    keyframe: bool,
    has_picture: bool,
    has_parameters: bool,
    waiting_for_idr: bool,
    dropped: u32,
}

impl AccessUnits {
    fn reset_unit(&mut self, timestamp: Option<u32>) {
        self.timestamp = timestamp;
        self.data.clear();
        self.fragment = None;
        self.damaged = false;
        self.keyframe = false;
        self.has_picture = false;
        self.has_parameters = false;
    }

    fn reject_unit(&mut self) {
        if !self.damaged {
            self.dropped += 1;
            self.damaged = true;
        }
        self.waiting_for_idr = true;
        self.data.clear();
    }

    fn discontinuity(&mut self) {
        if self.timestamp.is_some() {
            self.reject_unit();
        }
        self.reset_unit(None);
        // The first timestamp past a hole can start with an apparently valid
        // NAL, but we cannot know whether an earlier slice of it was lost.
        self.discard_next = true;
        self.waiting_for_idr = true;
    }

    fn push(&mut self, packet: &RtpPacket) -> Option<Unit> {
        if packet.header.padding && packet.payload.is_empty() {
            return None;
        }
        let time = packet.header.timestamp;
        if self.timestamp != Some(time) {
            if self.timestamp.is_some() {
                // No marker closed the previous timestamp; do not concatenate it.
                self.reject_unit();
            }
            self.reset_unit(Some(time));
            if std::mem::take(&mut self.discard_next) {
                self.reject_unit();
            }
        }
        if !self.damaged
            && !h264::parse(&packet.payload).is_some_and(|payload| self.append(payload))
        {
            self.reject_unit();
        }
        if !packet.header.marker {
            return None;
        }
        if self.fragment.is_some() {
            self.reject_unit();
        }
        let unit = if self.damaged {
            None
        } else if self.has_picture {
            if self.waiting_for_idr && !self.keyframe {
                self.dropped += 1;
                None
            } else {
                self.waiting_for_idr = false;
                Some(Unit::Picture {
                    data: std::mem::take(&mut self.data),
                    keyframe: self.keyframe,
                })
            }
        } else if self.has_parameters {
            Some(Unit::Parameters(std::mem::take(&mut self.data)))
        } else {
            None
        };
        self.reset_unit(None);
        unit
    }

    fn append(&mut self, payload: Payload<'_>) -> bool {
        match payload {
            Payload::Single(unit) => self.append_nal(unit),
            Payload::StapA(units) => units.into_iter().all(|unit| self.append_nal(unit)),
            Payload::FuA {
                header,
                start,
                end,
                data,
            } => {
                if start {
                    if self.fragment.is_some() || !self.append_nal(&[header]) {
                        return false;
                    }
                    self.fragment = Some(header);
                } else if self.fragment != Some(header) {
                    return false;
                }
                if end {
                    self.fragment = None;
                }
                self.append_bytes(data)
            }
        }
    }

    fn append_nal(&mut self, unit: &[u8]) -> bool {
        if self.fragment.is_some() || !self.append_bytes(&START_CODE) || !self.append_bytes(unit) {
            return false;
        }
        let kind = unit[0] & 31;
        self.keyframe |= kind == 5;
        self.has_picture |= (1..=5).contains(&kind);
        self.has_parameters |= matches!(kind, 7 | 8);
        true
    }

    fn append_bytes(&mut self, data: &[u8]) -> bool {
        if data.len() > MAX_ACCESS_UNIT_BYTES - self.data.len() {
            return false;
        }
        self.data.extend_from_slice(data);
        true
    }

    fn take_dropped(&mut self) -> u32 {
        std::mem::take(&mut self.dropped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use webrtc::rtp::header::Header;

    fn packet(sequence: u16, timestamp: u32, marker: bool, payload: &'static [u8]) -> RtpPacket {
        RtpPacket {
            header: Header {
                sequence_number: sequence,
                timestamp,
                marker,
                ..Default::default()
            },
            payload: Bytes::from_static(payload),
        }
    }

    fn picture(keyframe: bool, nal: &[u8]) -> Vec<Unit> {
        vec![Unit::Picture {
            data: [START_CODE.as_slice(), nal].concat(),
            keyframe,
        }]
    }

    #[test]
    fn fragmented_idr_survives_reordering_and_rtx_across_sequence_wrap() {
        let now = Instant::now();
        let mut receiver = VideoReceiver::new();
        assert!(
            receiver
                .receive(packet(u16::MAX, 90, false, &[0x7c, 0x85, 1]), now)
                .is_empty()
        );
        assert!(
            receiver
                .receive(packet(1, 90, true, &[0x7c, 0x45, 3]), now)
                .is_empty()
        );
        assert_eq!(receiver.maintain(now).1, Some(Feedback::Nack(vec![0])));
        let repaired = farwing_rtc_wire::recover_rtx_packet(
            packet(20, 90, false, &[0, 0, 0x7c, 0x05, 2]),
            98,
            1,
        )
        .unwrap();
        assert_eq!(
            receiver.receive(repaired.clone(), now),
            picture(true, &[0x65, 1, 2, 3])
        );
        assert!(receiver.receive(repaired, now).is_empty());
        assert_eq!(receiver.maintain(now + KEYFRAME_INTERVAL).1, None);
    }

    #[test]
    fn a_gap_expires_without_more_packets_and_only_a_complete_idr_recovers() {
        let now = Instant::now();
        let mut receiver = VideoReceiver::new();
        assert_eq!(
            receiver.receive(packet(1, 90, true, &[0x65, 1]), now),
            picture(true, &[0x65, 1])
        );
        assert!(
            receiver
                .receive(packet(2, 91, false, &[0x7c, 0x85, 1]), now)
                .is_empty()
        );
        assert!(
            receiver
                .receive(packet(4, 91, true, &[0x7c, 0x45, 3]), now)
                .is_empty()
        );
        assert_eq!(receiver.maintain(now).1, Some(Feedback::Nack(vec![3])));
        assert_eq!(
            receiver.maintain(now + NACK_INTERVAL).1,
            Some(Feedback::Nack(vec![3]))
        );
        assert_eq!(
            receiver.maintain(now + REPAIR_WAIT),
            (vec![], Some(Feedback::Keyframe))
        );
        assert!(
            receiver
                .receive(packet(5, 92, true, &[0x61, 1]), now + REPAIR_WAIT)
                .is_empty()
        );
        assert_eq!(
            receiver.receive(packet(6, 93, true, &[0x65, 4]), now + REPAIR_WAIT),
            picture(true, &[0x65, 4])
        );
        assert_eq!(
            receiver.maintain(now + REPAIR_WAIT + KEYFRAME_INTERVAL).1,
            None
        );
    }

    #[test]
    fn missing_marker_does_not_mix_timestamps() {
        let now = Instant::now();
        let mut receiver = VideoReceiver::new();
        assert!(
            receiver
                .receive(packet(1, 90, false, &[0x61, 7]), now)
                .is_empty()
        );
        assert_eq!(
            receiver.receive(packet(2, 91, true, &[0x65, 2]), now),
            picture(true, &[0x65, 2])
        );
    }

    #[test]
    fn incomplete_idr_does_not_unlock_and_parameter_sets_pass_without_a_picture() {
        let now = Instant::now();
        let mut receiver = VideoReceiver::new();
        assert!(
            receiver
                .receive(packet(1, 90, true, &[0x7c, 0x85, 1]), now)
                .is_empty()
        );
        assert!(
            receiver
                .receive(packet(2, 91, true, &[0x61, 2]), now)
                .is_empty()
        );
        assert_eq!(
            receiver.receive(packet(3, 92, true, &[0x78, 0, 1, 0x67, 0, 1, 0x68]), now),
            vec![Unit::Parameters(vec![0, 0, 0, 1, 0x67, 0, 0, 0, 1, 0x68])]
        );
        assert!(
            receiver
                .receive(packet(4, 93, true, &[0x61, 3]), now)
                .is_empty()
        );
        assert_eq!(
            receiver.receive(packet(5, 94, true, &[0x65, 4]), now),
            picture(true, &[0x65, 4])
        );
    }

    #[test]
    fn nacks_skip_queued_sequences_and_padding_does_not_damage_a_picture() {
        let now = Instant::now();
        let mut receiver = VideoReceiver::new();
        assert!(
            receiver
                .receive(packet(10, 90, false, &[0x7c, 0x85, 1]), now)
                .is_empty()
        );
        assert!(
            receiver
                .receive(packet(12, 90, false, &[0x7c, 0x05, 2]), now)
                .is_empty()
        );
        assert!(
            receiver
                .receive(packet(14, 90, true, &[0x7c, 0x45, 3]), now)
                .is_empty()
        );
        assert_eq!(receiver.maintain(now).1, Some(Feedback::Nack(vec![11, 13])));
        let pad = |seq| {
            let mut p = packet(seq, 90, false, &[]);
            p.header.padding = true;
            p
        };
        assert!(receiver.receive(pad(11), now).is_empty());
        assert_eq!(
            receiver.receive(pad(13), now),
            picture(true, &[0x65, 1, 2, 3])
        );
    }
}
