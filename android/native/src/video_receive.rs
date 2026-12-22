//! Bridge the shared video sink into bounded decoder FIFOs.
//!
//! Used directly by `VideoTrackManager` attachments and by the legacy
//! `subscribe` entry point that `net/rtc.rs` still calls.
use crate::{net::ReceiverCounters, software_decode, video_output};
use farwing_client_core::diagnostics::performance::PerformanceMonitor;
use farwing_client_core::media::VideoCodec;
use farwing_client_core::media::decoder::stream::extract_parameter_sets;
use farwing_net::{rtc::EncodedVideoFrame, video_receiver::VideoDecodeResult};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub(crate) const MAX_ACCESS_UNIT_BYTES: usize = 8 << 20;

pub(crate) enum DecodeCommand {
    Seed(Vec<u8>),
    Picture(EncodedVideoFrame),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DecoderKind {
    SoftwareH264,
    MediaCodec { codec: VideoCodec, bit10: bool },
}

/// Pure choice of decoding backend for an incoming stream format.
///
/// 4:4:4 8-bit H.264 always uses `farwing-h264` software decode (`Chroma::Yuv444`),
/// and on non-Android hosts all H.264 uses the software decoder. HEVC 10-bit
/// selects MediaCodec with `bit10` (P010 output) only when allowed.
pub(crate) fn select_decoder_kind(
    codec: VideoCodec,
    chroma_format_idc: u8,
    bit_depth_luma: u8,
    allow_10bit: bool,
    android: bool,
) -> Option<DecoderKind> {
    match codec {
        VideoCodec::H264 => {
            if !android || chroma_format_idc == 3 {
                Some(DecoderKind::SoftwareH264)
            } else {
                Some(DecoderKind::MediaCodec {
                    codec: VideoCodec::H264,
                    bit10: false,
                })
            }
        }
        VideoCodec::H265 | VideoCodec::Av1 => {
            if android {
                Some(DecoderKind::MediaCodec {
                    codec,
                    bit10: allow_10bit && bit_depth_luma >= 10,
                })
            } else {
                None
            }
        }
    }
}

pub(crate) struct BridgeParams {
    pub latest: Arc<video_output::Latest>,
    pub display: (u32, u32),
    pub default_codec: VideoCodec,
    pub counters: Arc<ReceiverCounters>,
    /// Per-track performance monitor for decoded/presented drop accounting.
    pub performance: PerformanceMonitor,
    pub allow_10bit: bool,
    pub lossless444: bool,
    pub connection: Option<Arc<webrtc::peer_connection::RTCPeerConnection>>,
    pub payload_type: Option<u8>,
    /// Shared across sequential attachments publishing into `latest`; bridge
    /// advances it for every decoder worker it starts. If None, a private guard
    /// is created for this bridge.
    pub epoch_guard: Option<Arc<video_output::EpochGuard>>,
    pub present_cb: Option<Arc<dyn Fn(Instant) + Send + Sync>>,
    pub stop: CancellationToken,
}

pub(crate) fn spawn_bridge(
    frames: tokio::sync::mpsc::UnboundedReceiver<EncodedVideoFrame>,
    params: BridgeParams,
) -> tokio::task::JoinHandle<()> {
    crate::runtime().spawn(run_bridge(frames, params))
}

struct ActiveDecoder {
    kind: DecoderKind,
    tx: mpsc::SyncSender<DecodeCommand>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SendOutcome {
    Sent,
    Full,
    Disconnected,
}

fn try_send_command(
    tx: &mpsc::SyncSender<DecodeCommand>,
    command: DecodeCommand,
) -> (SendOutcome, Option<DecodeCommand>) {
    match tx.try_send(command) {
        Ok(()) => (SendOutcome::Sent, None),
        Err(mpsc::TrySendError::Full(cmd)) => (SendOutcome::Full, Some(cmd)),
        Err(mpsc::TrySendError::Disconnected(cmd)) => (SendOutcome::Disconnected, Some(cmd)),
    }
}

fn complete_if_picture(command: DecodeCommand, result: VideoDecodeResult) {
    if let DecodeCommand::Picture(frame) = command {
        frame.completion.complete(result);
    }
}

struct Bridge {
    frames: tokio::sync::mpsc::UnboundedReceiver<EncodedVideoFrame>,
    params: BridgeParams,
    epoch_guard: Arc<video_output::EpochGuard>,
    active: Option<ActiveDecoder>,
    needs_idr: bool,
    started: bool,
    sdp_seed: Option<Vec<u8>>,
    sdp_loaded: bool,
    h264_sw_fallback: bool,
    logged_unsupported: bool,
}

impl Bridge {
    fn new(
        frames: tokio::sync::mpsc::UnboundedReceiver<EncodedVideoFrame>,
        params: BridgeParams,
    ) -> Self {
        let epoch_guard = params
            .epoch_guard
            .clone()
            .unwrap_or_else(|| Arc::new(video_output::EpochGuard::new()));
        Self {
            frames,
            params,
            epoch_guard,
            active: None,
            needs_idr: true,
            started: false,
            sdp_seed: None,
            sdp_loaded: false,
            h264_sw_fallback: false,
            logged_unsupported: false,
        }
    }

    async fn handle_frame(&mut self, frame: EncodedVideoFrame) {
        self.params.counters.received();
        if frame.data.len() > MAX_ACCESS_UNIT_BYTES {
            frame.completion.complete(VideoDecodeResult::InvalidInput);
            self.params.counters.dropped();
            self.needs_idr = true;
            return;
        }

        let codec = frame.codec;
        let chroma = frame.parameter_format.map_or(1, |f| f.chroma_format_idc);
        let depth = frame.parameter_format.map_or(
            if frame.color_space.is_some_and(|c| c.transfer == 16) {
                10
            } else {
                8
            },
            |f| f.bit_depth_luma,
        );
        let kind = if self.h264_sw_fallback && codec == VideoCodec::H264 {
            Some(DecoderKind::SoftwareH264)
        } else {
            select_decoder_kind(
                codec,
                chroma,
                depth,
                self.params.allow_10bit,
                cfg!(target_os = "android"),
            )
        };
        let Some(kind) = kind else {
            if !self.logged_unsupported {
                self.logged_unsupported = true;
                log::warn!("no decoder available for {codec:?} on this target; dropping stream");
            }
            frame.completion.complete(VideoDecodeResult::InvalidInput);
            self.params.counters.dropped();
            self.needs_idr = true;
            return;
        };

        if self.needs_idr && !frame.keyframe {
            frame.completion.complete(VideoDecodeResult::InvalidInput);
            self.params.counters.dropped();
            return;
        }

        // Switch decoder cleanly if codec/bit-depth/chroma backend changed.
        if self.active.as_ref().is_some_and(|a| a.kind != kind) {
            self.active = None;
        }

        let mut spawned_now = false;
        if self.active.is_none() {
            let (tx, rx) = mpsc::sync_channel::<DecodeCommand>(4);
            let epoch = self.epoch_guard.advance();
            match kind {
                DecoderKind::SoftwareH264 => {
                    software_decode::spawn(
                        rx,
                        self.params.latest.clone(),
                        software_decode::Options {
                            counters: self.params.counters.clone(),
                            performance: self.params.performance.clone(),
                            epoch: Some((self.epoch_guard.clone(), epoch)),
                            present_cb: self.params.present_cb.clone(),
                        },
                    );
                }
                DecoderKind::MediaCodec {
                    codec: mc_codec,
                    bit10,
                } => {
                    #[cfg(target_os = "android")]
                    {
                        crate::media_codec::spawn_with_options(
                            rx,
                            self.params.latest.clone(),
                            self.params.counters.clone(),
                            self.params.display,
                            mc_codec,
                            self.params.performance.clone(),
                            crate::media_codec::MediaCodecOptions {
                                bit10,
                                epoch: Some((self.epoch_guard.clone(), epoch)),
                                present_cb: self.params.present_cb.clone(),
                            },
                        );
                    }
                    #[cfg(not(target_os = "android"))]
                    {
                        let _ = (rx, mc_codec, bit10);
                    }
                }
            }
            self.active = Some(ActiveDecoder { kind, tx });
            self.needs_idr = true;
            self.started = false;
            spawned_now = true;
        }

        // A freshly spawned decoder starts on a keyframe, never a delta frame.
        if (spawned_now || self.needs_idr) && !frame.keyframe {
            frame.completion.complete(VideoDecodeResult::InvalidInput);
            self.params.counters.dropped();
            self.needs_idr = true;
            return;
        }

        if !self.started {
            self.started = true;
            let seed = match kind {
                DecoderKind::SoftwareH264 => {
                    if !self.sdp_loaded {
                        self.sdp_loaded = true;
                        self.sdp_seed = self.load_sdp_seed().await;
                    }
                    self.sdp_seed.clone().or_else(|| {
                        extract_parameter_sets(VideoCodec::H264, &frame.data).map(|b| b.to_vec())
                    })
                }
                DecoderKind::MediaCodec { codec: mc, .. } => {
                    extract_parameter_sets(mc, &frame.data).map(|b| b.to_vec())
                }
            };
            if let Some(seed) = seed {
                if let Some(active) = self.active.as_ref() {
                    let (outcome, unsent) = try_send_command(&active.tx, DecodeCommand::Seed(seed));
                    if outcome != SendOutcome::Sent {
                        if let Some(cmd) = unsent {
                            complete_if_picture(cmd, VideoDecodeResult::InvalidInput);
                        }
                        if outcome == SendOutcome::Disconnected {
                            self.on_decoder_disconnected(kind, false);
                            frame.completion.complete(VideoDecodeResult::InvalidInput);
                            self.params.counters.dropped();
                            self.needs_idr = true;
                            return;
                        }
                    }
                }
            }
        }

        let is_keyframe = frame.keyframe;
        let mut tx_clone = self.active.as_ref().map(|a| a.tx.clone());
        let outcome = if let Some(tx) = tx_clone.take() {
            let (outcome, unsent) = try_send_command(&tx, DecodeCommand::Picture(frame));
            if let Some(cmd) = unsent {
                match outcome {
                    SendOutcome::Full => complete_if_picture(cmd, VideoDecodeResult::Error),
                    _ => complete_if_picture(cmd, VideoDecodeResult::InvalidInput),
                }
            }
            outcome
        } else {
            SendOutcome::Disconnected
        };

        match outcome {
            SendOutcome::Sent => {
                self.needs_idr = false;
            }
            SendOutcome::Full => {
                // Predecode queue overflow: decoder has not decoded this picture.
                self.needs_idr = true;
                self.params.counters.dropped();
            }
            SendOutcome::Disconnected => {
                self.params.counters.dropped();
                self.on_decoder_disconnected(kind, is_keyframe);
                self.needs_idr = true;
            }
        }
    }

    fn on_decoder_disconnected(&mut self, kind: DecoderKind, _was_keyframe: bool) {
        self.active = None;
        self.started = false;
        if kind
            == (DecoderKind::MediaCodec {
                codec: VideoCodec::H264,
                bit10: false,
            })
        {
            // MediaCodec H.264 failed or died: use pure-Rust H.264 for the next IDR.
            log::warn!("MediaCodec H.264 disconnected; falling back to software H.264");
            self.h264_sw_fallback = true;
        }
    }

    async fn load_sdp_seed(&self) -> Option<Vec<u8>> {
        let connection = self.params.connection.as_ref()?;
        let description =
            tokio::time::timeout(Duration::from_millis(500), connection.remote_description())
                .await
                .ok()
                .flatten()?;
        if self.params.payload_type.is_some() {
            sdp_h264_seed_for_payload(&description.sdp, self.params.payload_type)
        } else {
            sdp_h264_seed(&description.sdp)
        }
    }

    fn finish(&mut self) {
        self.active = None;
        while let Ok(frame) = self.frames.try_recv() {
            frame.completion.complete(VideoDecodeResult::InvalidInput);
        }
    }
}

async fn run_bridge(
    frames: tokio::sync::mpsc::UnboundedReceiver<EncodedVideoFrame>,
    params: BridgeParams,
) {
    log::debug!(
        "video bridge started (codec={:?}, allow_10bit={}, lossless444={})",
        params.default_codec,
        params.allow_10bit,
        params.lossless444
    );
    let stop = params.stop.clone();
    let mut bridge = Bridge::new(frames, params);
    loop {
        tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            maybe = bridge.frames.recv() => {
                let Some(frame) = maybe else { break; };
                bridge.handle_frame(frame).await;
            }
        }
    }
    bridge.finish();
}

/// Follow the shared controller's video sink into a decoder. Kept with its
/// exact signature for `net/rtc.rs`; new code uses `VideoTrackManager`.
#[allow(dead_code)]
pub(crate) fn subscribe(
    frames: tokio::sync::mpsc::UnboundedReceiver<EncodedVideoFrame>,
    connection: Arc<webrtc::peer_connection::RTCPeerConnection>,
    display: (u32, u32),
    codec: VideoCodec,
    counters: Arc<ReceiverCounters>,
    performance: PerformanceMonitor,
) -> video_output::Receiver {
    let (latest, receiver) = video_output::channel();
    let _task = spawn_bridge(
        frames,
        BridgeParams {
            latest,
            display,
            default_codec: codec,
            counters,
            performance,
            allow_10bit: false,
            lossless444: false,
            connection: Some(connection),
            payload_type: None,
            epoch_guard: None,
            present_cb: None,
            stop: CancellationToken::new(),
        },
    );
    receiver
}

fn parse_sprop_value(value: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let value = value.split(';').next()?.trim();
    let mut seed = Vec::new();
    for part in value.split(',') {
        let nal = base64::engine::general_purpose::STANDARD
            .decode(part.trim())
            .ok()?;
        if nal
            .first()
            .is_none_or(|header| !matches!(header & 31, 7 | 8))
        {
            return None;
        }
        seed.extend_from_slice(&[0, 0, 0, 1]);
        seed.extend_from_slice(&nal);
    }
    (!seed.is_empty()).then_some(seed)
}

fn sdp_h264_seed(sdp: &str) -> Option<Vec<u8>> {
    let value = sdp
        .lines()
        .find_map(|line| line.split("sprop-parameter-sets=").nth(1))?;
    parse_sprop_value(value)
}

/// Find `sprop-parameter-sets` for a specific RTP payload type so tracks on
/// other payload types never receive the wrong SPS/PPS.
fn sdp_h264_seed_for_payload(sdp: &str, payload_type: Option<u8>) -> Option<Vec<u8>> {
    let Some(pt) = payload_type else {
        return sdp_h264_seed(sdp);
    };
    for line in sdp.lines() {
        let Some(rest) = line.trim().strip_prefix("a=fmtp:") else {
            continue;
        };
        let Some((pt_part, params)) = rest.split_once(char::is_whitespace) else {
            continue;
        };
        if pt_part.trim().parse::<u8>().ok() != Some(pt) {
            continue;
        }
        if let Some(value) = params.split("sprop-parameter-sets=").nth(1) {
            return parse_sprop_value(value);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdp_only_seeds_sps_and_pps() {
        assert_eq!(
            sdp_h264_seed("a=fmtp:98 sprop-parameter-sets=ZwE=,aAI=;foo=1"),
            Some(vec![0, 0, 0, 1, 103, 1, 0, 0, 0, 1, 104, 2])
        );
        assert_eq!(sdp_h264_seed("a=fmtp:98 sprop-parameter-sets=ZQE="), None);
    }

    #[test]
    fn sdp_seed_selects_matching_payload_type() {
        let sdp = "m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=rtpmap:96 H264/90000\r\na=fmtp:96 sprop-parameter-sets=ZwE=,aAI=\r\nm=video 9 UDP/TLS/RTP/SAVPF 98\r\na=rtpmap:98 H264/90000\r\na=fmtp:98 sprop-parameter-sets=Z0I=,aAM=\r\n";
        assert_eq!(
            sdp_h264_seed_for_payload(sdp, Some(98)),
            Some(vec![0, 0, 0, 1, 103, 66, 0, 0, 0, 1, 104, 3])
        );
        assert!(sdp_h264_seed_for_payload(sdp, Some(97)).is_none());
        assert!(sdp_h264_seed_for_payload(sdp, None).is_some());
    }

    #[test]
    fn decoder_selection_respects_chroma_bit_depth_and_platform() {
        assert_eq!(
            select_decoder_kind(VideoCodec::H264, 1, 8, false, true),
            Some(DecoderKind::MediaCodec {
                codec: VideoCodec::H264,
                bit10: false
            })
        );
        assert_eq!(
            select_decoder_kind(VideoCodec::H264, 3, 8, false, true),
            Some(DecoderKind::SoftwareH264)
        );
        assert_eq!(
            select_decoder_kind(VideoCodec::H264, 1, 8, false, false),
            Some(DecoderKind::SoftwareH264)
        );
        assert_eq!(
            select_decoder_kind(VideoCodec::H265, 1, 10, true, true),
            Some(DecoderKind::MediaCodec {
                codec: VideoCodec::H265,
                bit10: true
            })
        );
        assert_eq!(
            select_decoder_kind(VideoCodec::H265, 1, 10, false, true),
            Some(DecoderKind::MediaCodec {
                codec: VideoCodec::H265,
                bit10: false
            })
        );
        assert_eq!(
            select_decoder_kind(VideoCodec::H265, 1, 10, true, false),
            None
        );
        assert_eq!(
            select_decoder_kind(VideoCodec::Av1, 1, 8, true, true),
            Some(DecoderKind::MediaCodec {
                codec: VideoCodec::Av1,
                bit10: false
            })
        );
    }
}
