//! Bridge the shared video sink into the bounded MediaCodec FIFO.
use crate::{net::ReceiverCounters, video_output};
use farwing_client_core::diagnostics::performance::PerformanceMonitor;
use farwing_client_core::media::VideoCodec;
use farwing_client_core::media::decoder::stream::extract_parameter_sets;
use farwing_net::{rtc::EncodedVideoFrame, video_receiver::VideoDecodeResult};
use std::sync::{Arc, mpsc};

pub(crate) const MAX_ACCESS_UNIT_BYTES: usize = 8 << 20;

pub(crate) enum DecodeCommand {
    Seed(Vec<u8>),
    Picture(EncodedVideoFrame),
}

/// Follow the shared controller's video sink into the decoder. The shared
/// peer hands every access unit of the subscribed track to this queue; the
/// bridge seeds the decoder from the SDP (H.264) or the first keyframe
/// (H.265, AV1) and drops what the decoder cannot take until the next
/// keyframe.
pub(crate) fn subscribe(
    mut frames: tokio::sync::mpsc::UnboundedReceiver<EncodedVideoFrame>,
    connection: Arc<webrtc::peer_connection::RTCPeerConnection>,
    display: (u32, u32),
    codec: VideoCodec,
    counters: Arc<ReceiverCounters>,
    performance: PerformanceMonitor,
) -> video_output::Receiver {
    let (decoder, output) = spawn_decoder(display, codec, counters.clone(), performance);
    tokio::spawn(async move {
        // Seed before the first picture, never before the answer has been
        // verified by the signal driver.
        let mut started = false;
        let mut needs_idr = true;
        while let Some(frame) = frames.recv().await {
            counters.received();
            if !started {
                started = true;
                // H.264 parameter sets come in the SDP. H.265 and AV1 carry
                // theirs in-band with the first keyframe, like the desktop's
                // decoder extracts them.
                if codec == VideoCodec::H264
                    && let Some(answer) = connection.remote_description().await
                    && let Some(seed) = sdp_h264_seed(&answer.sdp)
                    && decoder.try_send(DecodeCommand::Seed(seed)).is_err()
                {
                    break;
                }
            }
            if frame.codec != codec
                || frame.data.len() > MAX_ACCESS_UNIT_BYTES
                || (needs_idr && !frame.keyframe)
            {
                frame.completion.complete(VideoDecodeResult::InvalidInput);
                counters.dropped();
                needs_idr = true;
                continue;
            }
            if needs_idr
                && codec != VideoCodec::H264
                && let Some(seed) = extract_parameter_sets(codec, &frame.data)
                && decoder
                    .try_send(DecodeCommand::Seed(seed.to_vec()))
                    .is_err()
            {
                break;
            }
            match decoder.try_send(DecodeCommand::Picture(frame)) {
                Ok(()) => needs_idr = false,
                Err(mpsc::TrySendError::Disconnected(_)) => break,
                Err(mpsc::TrySendError::Full(command)) => {
                    if let DecodeCommand::Picture(frame) = command {
                        frame.completion.complete(VideoDecodeResult::Error);
                    }
                    needs_idr = true;
                    counters.dropped();
                }
            }
        }
    });
    output
}

/// The decoder opens for the picture the host may send — the phone's own
/// screen, because the host never encodes above what the controller reports —
/// and renders at that size.
fn spawn_decoder(
    display: (u32, u32),
    codec: VideoCodec,
    counters: std::sync::Arc<ReceiverCounters>,
    performance: PerformanceMonitor,
) -> (
    std::sync::mpsc::SyncSender<DecodeCommand>,
    video_output::Receiver,
) {
    let (sender, receiver) = std::sync::mpsc::sync_channel::<DecodeCommand>(4);
    let (frame_sender, frame_receiver) = video_output::channel();
    #[cfg(target_os = "android")]
    crate::media_codec::spawn(
        receiver,
        frame_sender,
        counters,
        display,
        codec,
        performance,
    );
    #[cfg(not(target_os = "android"))]
    {
        let _ = (display, codec);
        let _ = std::thread::Builder::new()
            .name("yonder-h264".to_owned())
            .spawn(move || {
                let mut decoder = farwing_h264::stream::Decoder::new();
                let mut waiting_for_idr = true;
                while let Ok(command) = receiver.recv() {
                    match command {
                        DecodeCommand::Seed(data) => {
                            if let Err(error) = decoder.seed(&data) {
                                log::warn!("H.264 decoder seed failed: {error:?}");
                            }
                        }
                        DecodeCommand::Picture(frame) => {
                            let keyframe = frame.keyframe;
                            let arrived = frame.assembled_at;
                            let data = frame.data;
                            if waiting_for_idr && !keyframe {
                                frame.completion.complete(VideoDecodeResult::InvalidInput);
                                counters.dropped();
                                continue;
                            }
                            let started = std::time::Instant::now();
                            match decoder.submit(&data, 0) {
                                Ok(outputs) => {
                                    frame.completion.complete(VideoDecodeResult::Decoded);
                                    waiting_for_idr = false;
                                    for output in outputs {
                                        let picture = &output.picture;
                                        let crop = picture.crop;
                                        let mut packed = Vec::new();
                                        if picture.chroma != farwing_h264::picture::Chroma::Yuv420
                                            || picture.pack_into(&mut packed).is_err()
                                        {
                                            counters.dropped();
                                            continue;
                                        }
                                        counters.decoded(started.elapsed());
                                        let decoded = std::time::Instant::now();
                                        performance.record_decoded_frame(
                                            decoded,
                                            crop.width as u32,
                                            crop.height as u32,
                                            keyframe,
                                            started.elapsed(),
                                        );
                                        let image = crate::yuv::nv12_to_rgba(
                                            &packed,
                                            crop.width,
                                            crop.height,
                                            crop.width,
                                            crop.height,
                                        );
                                        let timing = video_output::Timing {
                                            assembled: arrived,
                                            submitted: started,
                                            decoded,
                                            converted: std::time::Instant::now(),
                                        };
                                        if frame_sender.publish(video_output::Frame {
                                            image,
                                            timing: Some(timing),
                                        }) {
                                            counters.dropped();
                                        }
                                    }
                                }
                                Err(error) => {
                                    frame.completion.complete(VideoDecodeResult::Error);
                                    waiting_for_idr = true;
                                    counters.dropped();
                                    log::debug!("H.264 preview decoder waiting for IDR: {error:?}");
                                }
                            }
                        }
                    }
                }
            });
    }
    (sender, frame_receiver)
}

fn sdp_h264_seed(sdp: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let value = sdp
        .lines()
        .find_map(|line| line.split("sprop-parameter-sets=").nth(1))?
        .split(';')
        .next()?
        .trim();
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
}
